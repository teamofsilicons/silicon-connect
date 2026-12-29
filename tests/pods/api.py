#!/usr/bin/env python3
"""Every route of Connect's API, called over HTTP: the normal case, without sign-in, with somebody else's sign-in,
and with wrong input. `tests/pods/api.sh` starts everything this needs and then runs it.

    python3 tests/pods/api.py --copy URL [--copy URL] [--neighbours URL] [--routes crates/server/src/main.rs]

With two copies the requests take turns between them, so what one copy writes the other one reads. Checks that prove
something only with two copies are listed as not proven when there is one (`shared_check`). At the end it compares
what it called with the routes in main.rs, and fails when a route, or one of the four cases of a route, is missing.
It ends with 0 when everything passed, with 1 after a failure, and with 2 when one copy proved less than two would.

A failed check names the check, the route and the status. Tokens, ids and contents are never printed.
"""
import argparse
import base64
import collections
import concurrent.futures
import hashlib
import hmac
import html
import http.client
import itertools
import json
from pathlib import Path
import re
import secrets
import sys
import threading
import time
from urllib.parse import quote, unquote, urlparse
import uuid

ROOT = Path(__file__).resolve().parents[2]
API = "/api/v1"
CASES = ("works", "unsigned", "stranger", "wrong")
JSON_ERRORS = (400, 415, 422)
NOTHING = object()

# Open on purpose: they answer without a sign-in.
OPEN = {
    "/health", "/healthz", "/readyz", "/interface-api", "/openapi.yaml", "/oauth/client-metadata.json", "/oauth/start",
    "/oauth/callback", "/webhooks/accounts", f"{API}/discovery", f"{API}/catalog", f"{API}/catalog/{{entry}}",
    f"{API}/services", f"{API}/services/{{service}}", f"{API}/downloads/{{ticket}}", "/api/{*unknown}",
}
# Cases that a route does not have, and why.
OWN_ONLY = "answers only about the caller, so nothing of somebody else can be named"
FOR_ALL = "the same answer for everybody"
NO_INPUT = "takes no input"
LINK = "whoever holds the one-time link or the signature may use it"
MISSING_CASES = {
    "/health": {"stranger": FOR_ALL, "wrong": NO_INPUT},
    "/healthz": {"stranger": FOR_ALL, "wrong": NO_INPUT},
    "/readyz": {"stranger": FOR_ALL, "wrong": NO_INPUT},
    "/interface-api": {"stranger": FOR_ALL, "wrong": NO_INPUT},
    "/openapi.yaml": {"stranger": FOR_ALL, "wrong": NO_INPUT},
    "/oauth/client-metadata.json": {"stranger": FOR_ALL, "wrong": NO_INPUT},
    "/oauth/start": {"stranger": LINK},
    "/webhooks/accounts": {"stranger": LINK},
    "/api/{*unknown}": {"unsigned": FOR_ALL, "stranger": FOR_ALL, "wrong": NO_INPUT},
    f"{API}/discovery": {"stranger": FOR_ALL, "wrong": NO_INPUT},
    f"{API}/me": {"stranger": OWN_ONLY},
    f"{API}/organizations": {"wrong": NO_INPUT},
    f"{API}/catalog": {"stranger": FOR_ALL, "wrong": NO_INPUT},
    f"{API}/catalog/{{entry}}": {"stranger": FOR_ALL},
    f"{API}/reviews": {"wrong": NO_INPUT},
    f"{API}/access": {"wrong": NO_INPUT},
    f"{API}/services": {"wrong": NO_INPUT},
    f"{API}/admin": {"wrong": NO_INPUT},
    f"{API}/requestable": {"wrong": NO_INPUT},
    f"{API}/confirmations": {"wrong": NO_INPUT},
    f"{API}/requests": {"wrong GET": NO_INPUT},
    f"{API}/contacts/connection": {"stranger": OWN_ONLY},
    f"{API}/contacts": {"stranger": OWN_ONLY},
    f"{API}/people/resolve": {"stranger": "finds any account by its exact id, as documented"},
    f"{API}/notifications/subscription": {"stranger": OWN_ONLY, "wrong": NO_INPUT},
    f"{API}/reports": {"stranger": OWN_ONLY},
    f"{API}/connections": {"wrong GET": NO_INPUT},
    f"{API}/hosts": {"wrong GET": NO_INPUT, "stranger POST": OWN_ONLY},
    f"{API}/directory": {"stranger POST": OWN_ONLY},
    f"{API}/downloads/{{ticket}}": {"stranger": LINK},
}


def routes_of(source):
    """Every (method, path) that `router()` in main.rs offers."""
    body = source[source.index("fn router("):]
    body = body[:body.index("\n}")]
    if re.search(r"\.(nest|merge|nest_service|route_service)\(", body):
        raise SystemExit("main.rs builds its router from parts now. Teach routes_of() about them.")
    found = set()
    for part in body.split(".route(")[1:]:
        path = re.match(r'\s*"([^"]+)"', part)
        methods = re.findall(r"(?:^|[\s.:,(])(get|post|put|patch|delete)\(", part)
        if not path or not methods:
            raise SystemExit("A .route(…) in main.rs could not be read. Teach routes_of() about it.")
        found.update((method.upper(), path[1]) for method in methods)
    return found


class Reply:
    def __init__(self, status, headers, raw):
        self.status, self.headers, self.raw = status, headers, raw
        try:
            self.json = json.loads(raw) if raw else None
        except ValueError:
            self.json = None
        self.data = self.json.get("data") if isinstance(self.json, dict) else None
        error = self.json.get("error") if isinstance(self.json, dict) else None
        self.code = error.get("code") if isinstance(error, dict) else None

    def shaped(self):
        """Whether this is our error: {"error": {code, message, recovery, outcome_unknown}}."""
        error = self.json.get("error") if isinstance(self.json, dict) else None
        return (isinstance(error, dict) and set(error) == {"code", "message", "recovery", "outcome_unknown"}
                and all(isinstance(error[key], str) and error[key] for key in ("code", "message")))


class Account:
    def __init__(self, view, token):
        self.uuid, self.id, self.token = view["uuid"], view["id"], token


class Client:
    """Calls the copies in turn, notes every route, and looks at every answer."""

    def __init__(self, copies, routes):
        self.copies, self.routes = copies, routes
        self.two = len(copies) > 1
        self.turn = itertools.count()
        self.lock = threading.Lock()
        self.cases = collections.defaultdict(set)   # (method, path) -> the cases that were checked
        self.passed, self.failed = 0, []
        self.across, self.skipped = [], []     # checks that need two copies
        self.never = set()       # secrets that no answer may ever contain
        self.mark = "hush" + secrets.token_hex(3)   # in the name of everything that only Ada may see
        self.area, self.slowest = "", (0, "", "")
        order = sorted({path for _, path in routes}, key=lambda p: (p.count("{*"), p.count("{"), -len(p)))
        self.patterns = [(path, re.compile("^" + re.sub(r"\\\{[^/]*\\\}", "[^/]+", re.escape(path).replace(r"\{\*unknown\}", ".+")) + "$")) for path in order]

    def route(self, path):
        path = path.partition("?")[0]
        return next((route for route, pattern in self.patterns if pattern.match(path)), "(no route)")

    def note(self, good, name, method="", path="", detail=""):
        with self.lock:
            if good:
                self.passed += 1
            else:
                line = f"FAIL  {self.area}: {name} | {method} {self.route(path) if path else ''} | {detail}"
                self.failed.append(line)
                print(line, flush=True)
        return good

    def send(self, method, path, who=None, body=NOTHING, raw=None, headers=None, copy=None, timeout=45):
        """One request. `copy` picks a copy (0 or 1); otherwise they take turns."""
        number = next(self.turn) if copy is None else copy
        address = urlparse(self.copies[number % len(self.copies)])
        headers = dict(headers or {})
        if who is not None:
            headers["Authorization"] = "Bearer " + (who if isinstance(who, str) else who.token)
        if body is not NOTHING:
            raw = json.dumps(body).encode()
        if raw is not None:
            headers.setdefault("Content-Type", "application/json")
        connection = http.client.HTTPConnection(address.hostname, address.port, timeout=timeout)
        started = time.monotonic()
        try:
            connection.request(method, path, raw, headers)
            answer = connection.getresponse()
            reply = Reply(answer.status, answer.headers, answer.read())
        except (OSError, http.client.HTTPException) as error:
            self.note(False, "the server answers", method, path, type(error).__name__)
            return Reply(0, {}, b"")
        finally:
            connection.close()
            self.slowest = max(self.slowest, (time.monotonic() - started, method, self.route(path)))
        text = reply.raw.decode("utf-8", "replace")
        if any(secret in text for secret in self.never):
            self.note(False, "an answer contains a secret", method, path, f"status {reply.status}")
        if path.startswith("/api/") and reply.status >= 400 and not reply.shaped():
            self.note(False, "errors have our shape", method, path, f"status {reply.status}, {reply.headers.get('Content-Type')}")
        return reply

    def unsaid(self, reply, path, body):
        """What an answer says beyond the names that the request itself gave. The mark alone is no name."""
        text = reply.raw.decode("utf-8", "replace")
        named = [unquote(part) for part in re.split(r"[/?&=]", path)] + re.findall(r'"([^"]*)"', json.dumps(body, default=str))
        for name in sorted(named, key=len, reverse=True):
            if self.mark in name and name != self.mark:
                text = text.replace(name, "")
        return text

    def want(self, case, name, method, path, status=200, code=None, **request):
        """Send a request and check its status. A stranger's answer may not contain anything that only Ada may see."""
        reply = self.send(method, path, **request)
        route = self.route(path)
        if case:
            with self.lock:
                self.cases[method, route].add(case)
        allowed = status if isinstance(status, tuple) else (status,)
        got = f"{reply.status} {reply.code or ''}".strip()
        good = reply.status in allowed and (code is None or reply.code == code)
        self.note(good, name, method, path, f"{case or 'step'}: expected {'/'.join(map(str, allowed))} {code or ''}, got {got}".replace(" ,", ","))
        if case in ("unsigned", "stranger") and self.mark in self.unsaid(reply, path, request.get("body")):
            self.note(False, name + " (shows something private)", method, path, f"status {reply.status}")
        self.last = (method, path)
        if request.get("copy"):
            self.shared_check(name)
        return reply

    def race(self, name, method, path, others, **request):
        """The same request four times at the same moment, on all copies: one of them works, the others are told no."""
        replies = together(4, lambda n: self.send(method, path, copy=n, **request))
        self.last = (method, path)
        with self.lock:
            self.cases[method, self.route(path)].add("works")
        self.ok(sorted(r.status for r in replies) == [200] + [others] * 3, name + " at the same moment: one counts", f"got {sorted(r.status for r in replies)}")
        self.shared_check(name + " at the same moment")
        return replies

    def shared_check(self, name):
        """This check needs two copies to prove that they share what they know."""
        (self.across if self.two else self.skipped).append(name)

    def ok(self, good, name, detail="the content is wrong"):
        """A check of what the last answer said."""
        return self.note(bool(good), name, *self.last, detail)


def together(count, action):
    """Run action(0), action(1) … at the same moment."""
    barrier = threading.Barrier(count)

    def one(number):
        barrier.wait()
        return action(number)
    with concurrent.futures.ThreadPoolExecutor(count) as pool:
        return list(pool.map(one, range(count)))


def until(test, seconds=10, pause=0.1):
    end = time.monotonic() + seconds
    while True:
        value = test()
        if value or time.monotonic() > end:
            return value
        time.sleep(pause)


class Test(Client):
    def __init__(self, copies, neighbours, routes):
        super().__init__(copies, routes)
        self.near = neighbours
        self.pool = concurrent.futures.ThreadPoolExecutor(8)
        self.tag = secrets.token_hex(3)
        for address in (neighbours + "/fixture/state", *(copy + "/health" for copy in copies)):
            if not until(lambda: self.answers(address), 90, 0.5):
                raise SystemExit("Nothing answers at " + address)
        state = self.standin("GET", neighbours + "/fixture/state")
        self.accounts, self.services = state["accounts"], state["services"]
        self.webhook_secret, self.app_secret = state["webhook_secret"], state["app_secret"]
        self.provider_token = "fixture-owner-token"
        self.never |= {self.webhook_secret, self.app_secret, self.provider_token, "provider_fixture_", "provider_refresh_fixture_", "provider_state_fixture_"}
        self.admin = self.sign_in({"uuid": state["admin"], "id": "c:admin"})
        self.ada, self.bob = self.account("carbon", "ada"), self.account("carbon", "bob")
        self.scout = self.account("silicon", "scout", self.ada)
        self.rex = self.account("silicon", "rex", self.bob)

    def answers(self, address):
        try:
            self.standin("GET", address)
            return True
        except (OSError, http.client.HTTPException, RuntimeError):
            return False

    # -- The stand-ins ---------------------------------------------------------------------------------------

    def standin(self, method, url, body=None, basic=None):
        address = urlparse(url)
        connection = http.client.HTTPConnection(address.hostname, address.port, timeout=30)
        headers = {"Content-Type": "application/json"}
        if basic:
            headers["Authorization"] = "Basic " + base64.b64encode(basic.encode()).decode()
        try:
            connection.request(method, address.path + ("?" + address.query if address.query else ""), None if body is None else json.dumps(body), headers)
            answer = connection.getresponse()
            raw = answer.read()
        finally:
            connection.close()
        if answer.status == 302:
            return answer.headers["Location"]
        if answer.status != 200:
            raise RuntimeError(f"a stand-in answered {answer.status} to {method} {address.path.split('/')[1]}")
        return json.loads(raw)

    def sign_in(self, view, **more):
        token = self.standin("POST", self.accounts + "/fixture/token", {"uuid": view["uuid"], **more})["access_token"]
        self.never.add(token)
        return Account(view, token)

    def account(self, kind, name, custodian=None):
        handle, dot, org = name.partition(".")
        body = {"kind": kind, "handle": f"{handle}-{self.tag}{dot}{org}"}
        if custodian:
            body["custodian"] = custodian.uuid
        return self.sign_in(self.standin("POST", self.accounts + "/fixture/accounts", body))

    def role(self, who, role):
        self.standin("PUT", self.near + "/fixture/role", {"uuid": who.uuid, "role": role})

    def provider(self):
        return self.standin("GET", self.services + "/fixture/stats")

    def deliver(self, body, secret=None, age=0, copy=None, case="works", status=200, name="a signed event is accepted", code=None, headers=None):
        """One event from Accounts, signed like Accounts signs it."""
        raw = body if isinstance(body, bytes) else json.dumps(body).encode()
        stamp = str(int(time.time()) - age)
        signature = hmac.new((secret or self.webhook_secret).encode(), stamp.encode() + b"." + raw, hashlib.sha256).hexdigest()
        signed = {"X-Accounts-Timestamp": stamp, "X-Accounts-Signature": "v1=" + signature}
        return self.want(case, name, "POST", "/webhooks/accounts", status, code, raw=raw, headers=signed if headers is None else headers, copy=copy)

    def event(self, kind, data, app="silicon-connect"):
        now = time.time()
        at = time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(now)) + f".{int(now * 1000) % 1000:03d}Z"
        return {"app_id": app, "data": data, "event_id": str(uuid.uuid4()), "occurred_at": at, "silicon": None, "type": kind}

    # -- Shortcuts -------------------------------------------------------------------------------------------

    def connection(self, who, name, address="/mcp/public", auth="none", **more):
        """A new connection of `who`, as a step of another check."""
        body = {"name": f"{name}-{self.tag}", "transport": "http", "url": self.services + address, "auth_mode": auth, **more}
        return self.want("works", "make a connection", "POST", f"{API}/connections", who=who, body=body).data or {"id": "missing", "version": 0}

    def tool(self, who, connection, tool, arguments=None, status=200, code=None, case="works", name=None, copy=None, **more):
        body = {"method": "tools/call", "params": {"name": tool, "arguments": arguments or {}}, **more}
        return self.want(case, name or f"call the tool {tool}", "POST", f"{API}/connections/{connection}/mcp", status, code, who=who, body=body, copy=copy)

    def share(self, who, connection, account, status=200, code=None, name="give access", **more):
        return self.want("works" if status == 200 else "wrong", name, "POST", f"{API}/connections/{connection}/access", status, code, who=who, body={"account": account, **more})

    def ended(self, who, call, copy=None):
        """A call once it is over, also when somebody has to answer first."""
        def over():
            data = self.send("GET", f"{API}/calls/{call}", who=who, copy=copy).data or {}
            return data if data.get("status") not in ("awaiting_confirmation", "running", "queued") else None
        return until(over, 15, 0.2) or {}

    # -- The checks, in this order ---------------------------------------------------------------------------

    def open_pages(self):
        for path in ("/health", "/healthz", "/readyz"):
            if ("GET", path) in self.routes:
                for copy in range(len(self.copies)):
                    self.want("works", "the server is well", "GET", path, copy=copy)
                self.want("unsigned", "it needs no sign-in", "GET", path)
        page = self.want("works", "the API description", "GET", "/interface-api")
        self.ok(b"# Silicon Connect API" in page.raw and page.headers["Content-Type"].startswith("text/plain"), "it is docs/API.md")
        page = self.want("works", "the OpenAPI file", "GET", "/openapi.yaml")
        self.ok(b"openapi:" in page.raw, "it is docs/openapi.yaml")
        for path in ("/interface-api", "/openapi.yaml"):
            self.want("unsigned", "documentation is public", "GET", path)
        found = self.want("works", "discovery", "GET", f"{API}/discovery")
        self.public_url = (found.data or {}).get("backend_url", "")
        self.ok(found.data and found.data["app_id"] == "silicon-connect" and found.data["callback_url"] == self.public_url + "/oauth/callback", "it names the app and the callback")
        self.ok(found.headers["X-Content-Type-Options"] == "nosniff" and found.headers["X-Frame-Options"] == "DENY" and found.headers["Cache-Control"] == "no-store", "every answer has the security headers")
        self.ok(found.headers["Access-Control-Allow-Origin"] == "*" and "Set-Cookie" not in found.headers, "browsers of other addresses may read it, and it sets no cookie")
        self.want("unsigned", "discovery is public", "GET", f"{API}/discovery")
        document = self.want("works", "Connect's own document for providers", "GET", "/oauth/client-metadata.json")
        self.ok(document.json and document.json.get("client_id") == self.public_url + "/oauth/client-metadata.json", "it names itself")
        self.want("unsigned", "providers read it without a sign-in", "GET", "/oauth/client-metadata.json")
        asked = self.want(None, "a browser asks first (CORS)", "OPTIONS", f"{API}/me", 204)
        self.ok("Authorization" in asked.headers.get("Access-Control-Allow-Headers", ""), "it may send the bearer")
        for method in ("GET", "POST"):
            self.want("works", "an unknown path answers 404", method, "/api/v1/nothing/here", 404, "not_found")
        self.want(None, "an unknown path outside the API answers 404", "GET", "/nothing", 404, "not_found")
        self.want(None, "a wrong method is refused", "PUT", f"{API}/me", 405, who=self.ada, body={})

    def signing_in(self):
        me = self.want("works", "who am I", "GET", f"{API}/me", who=self.ada).data or {}
        self.ok(me.get("uuid") == self.ada.uuid and me.get("id") == self.ada.id and me.get("kind") == "carbon" and me.get("custodian") is None and me.get("admin") is False, "a Carbon sees itself")
        me = self.want("works", "who am I, as a Silicon", "GET", f"{API}/me", who=self.scout).data or {}
        self.ok(me.get("kind") == "silicon" and (me.get("custodian") or {}).get("uuid") == self.ada.uuid, "a Silicon sees its custodian")
        me = self.want("works", "who am I, as an admin", "GET", f"{API}/me", who=self.admin).data or {}
        self.ok(me.get("admin") is True, "an admin is told so")
        path = f"{API}/me"
        self.want("wrong", "a token that is no token", "GET", path, 401, who="nonsense")
        head, body, signature = self.ada.token.split(".")
        self.want("wrong", "a changed signature", "GET", path, 401, who=f"{head}.{body}.{signature[::-1]}")
        self.want("wrong", "a proof for another app", "GET", path, 401, "proof_not_accepted", headers={"Authorization": "Proof sap_made_up"})
        self.want("wrong", "a password", "GET", path, 401, headers={"Authorization": "Basic YTpi"})
        self.want("wrong", "a cookie is no sign-in", "GET", path, 401, headers={"Cookie": "session=" + self.ada.token})
        now = int(time.time())
        for name, claims, code in (("an expired token", {"exp": now - 60}, "token_expired"), ("a token of another app", {"aud": "silicon-hook"}, "wrong_audience"),
                                   ("a token of another issuer", {"iss": "https://accounts.example"}, "wrong_issuer"), ("a token of tomorrow", {"nbf": now + 86400}, "token_not_yet_valid")):
            token = self.standin("POST", self.accounts + "/fixture/odd-token", {"uuid": self.ada.uuid, "claims": claims})["access_token"]
            self.want("wrong", name, "GET", path, 401, code, who=token)
        # Good signature and claims, but Accounts does not know this sign-in.
        token = self.standin("POST", self.accounts + "/fixture/odd-token", {"uuid": self.ada.uuid})["access_token"]
        self.want("wrong", "a sign-in that Accounts does not know", "GET", path, 401, who=token)

    def connections(self):
        ada, bob, path = self.ada, self.bob, f"{API}/connections"
        self.private = self.want("works", "make a connection", "POST", path, who=ada, body={"name": self.mark + "-private", "transport": "http", "url": self.services + "/mcp/public", "auth_mode": "none", "description": "Only Ada sees " + self.mark}).data or {"id": "missing", "version": 0}
        cid = self.private["id"]
        self.ok(self.private.get("access") == "owner" and self.private.get("status") == "ready" and (self.private.get("owner") or {}).get("uuid") == ada.uuid, "it belongs to Ada and is ready")
        for copy in range(len(self.copies)):
            seen = self.want("works", "every copy has it at once", "GET", f"{path}/{cid}", who=ada, copy=copy).data or {}
            self.ok(seen.get("name") == self.private.get("name") and seen.get("url") == self.services + "/mcp/public", "name and address are right")
        self.ok((self.want("works", "find it by name", "GET", f"{path}/{self.mark}-private", who=ada).data or {}).get("id") == cid, "the name finds the same one")
        self.ok(any(c["id"] == cid for c in self.want("works", "list connections", "GET", path, who=ada).data or []), "the list has it")
        self.want("stranger", "somebody else's list", "GET", path, who=bob)
        self.ok((self.want("works", "the custodian's Silicon does not see it", "GET", f"{path}/{cid}", 404, who=self.scout)).code == "not_found", "invited is the default")
        changed = self.want("works", "change it", "PATCH", f"{path}/{cid}", who=ada, body={"description": "Changed " + self.mark, "version": self.private["version"]}).data or {}
        self.ok(changed.get("version") == self.private["version"] + 1 and changed.get("description") == "Changed " + self.mark, "the version counts up")
        self.want("wrong", "an old version", "PATCH", f"{path}/{cid}", 409, "revision_conflict", who=ada, body={"description": "late", "version": self.private["version"]})
        self.race("four edits of one version", "PATCH", f"{path}/{cid}", 409, who=ada, body={"description": self.mark + " again", "version": changed.get("version", 0)})
        good = {"name": "x", "transport": "http", "url": self.services + "/mcp/public", "auth_mode": "none"}
        for name, change in (("no name", {"name": ""}), ("a name that is too long", {"name": "x" * 81}), ("a name with spaces", {"name": "a b"}), ("an unknown transport", {"transport": "carrier-pigeon"}),
                             ("an unknown sign-in kind", {"auth_mode": "guess"}), ("an unknown visibility", {"visibility": "world"}), ("no address", {"url": None}), ("an address that is none", {"url": "nonsense"}),
                             ("a password in the address", {"url": "https://a:b@example.com/mcp"}), ("a file address", {"url": "file:///etc/passwd"}), ("a description that is too long", {"description": "x" * 5000}),
                             ("stdio without a host", {"transport": "stdio", "command": "/bin/true", "url": None}), ("an unknown field", {"surprise": 1})):
            self.want("wrong", "make a connection with " + name, "POST", path, (400, 422), who=ada, body={**good, **change})
        for name, url in (("the server's own network", "http://10.0.0.8/mcp"), ("this machine", "http://127.0.0.1:5432/mcp"), ("the cloud's settings address", "http://169.254.169.254/latest")):
            self.want("wrong", f"make a connection to {name}", "POST", path, (400, 422), who=ada, body={**good, "name": "inside", "url": url})
        self.race("four new ones with the same name", "POST", path, 409, who=ada, body={**good, "name": "once-" + self.tag})
        self.want("works", "delete one", "DELETE", f"{path}/once-{self.tag}", who=ada)
        self.want(None, "it is gone", "GET", f"{path}/once-{self.tag}", 404, who=ada)
        self.shared = self.connection(ada, "shared")
        circle = self.connection(ada, "circle", visibility="circle")
        seen = self.want("works", "a circle is open to Ada's Silicon", "GET", f"{path}/{circle['id']}", who=self.scout).data or {}
        self.ok(seen.get("access") == "circle" and seen.get("url") is None and seen.get("can_manage") is False, "it may use it and does not see the address")
        self.want("stranger", "a circle is closed to others", "GET", f"{path}/{circle['id']}", 404, who=bob)

    def access(self):
        ada, bob, rex, path = self.ada, self.bob, self.rex, f"{API}/connections/{self.shared['id']}"
        grant = self.share(ada, self.shared["id"], bob.id, tools=["echo"]).data or {}
        self.ok(grant.get("tools") == ["echo"] and grant.get("role") == "use" and grant["account"]["uuid"] == bob.uuid, "for one tool")
        seen = self.want("works", "Bob sees it", "GET", path, who=bob).data or {}
        self.ok(seen.get("access") == "invited" and seen.get("allowed_tools") == ["echo"], "with his one tool")
        result = self.tool(bob, self.shared["id"], "echo", {"message": "hello"}).data or {}
        self.ok(((result.get("result") or {}).get("structuredContent") or {}).get("arguments") == {"message": "hello"}, "the service got his words")
        self.tool(bob, self.shared["id"], "write", {"value": "no"}, 403, "permission_required", "stranger", "a tool he has no access to")
        self.want("stranger", "resources need full access", "POST", path + "/mcp", 403, "permission_required", who=bob, body={"method": "resources/list"})
        self.ok(bob.uuid in [g["account"]["uuid"] for g in self.want("works", "who has access", "GET", path + "/access", who=ada).data or []], "Bob is on the list")
        overview = self.want("works", "all access at once", "GET", f"{API}/access", who=ada).data or []
        self.ok(any(c["connection_id"] == self.shared["id"] and any(g["account"]["uuid"] == bob.uuid for g in c["grants"]) for c in overview), "Bob is in the overview")
        self.want("stranger", "somebody else's overview", "GET", f"{API}/access", who=bob)
        for method, tail, body in (("GET", "/access", NOTHING), ("POST", "/access", {"account": rex.id}), ("PUT", "/policies", {"tool": "echo", "enabled": False}), ("PATCH", "", {"description": "mine"}), ("DELETE", "", NOTHING)):
            self.want("stranger", "somebody who may only use it changes nothing", method, path + tail, 403, who=bob, body=body)
        self.want("stranger", "nor removes others", "DELETE", f"{path}/access/{bob.uuid}", 403, who=bob)
        self.share(ada, self.shared["id"], ada.uuid, 400, name="the owner has access already")
        self.share(ada, self.shared["id"], "c:nobody-" + self.tag, 404, "unknown_account", "an unknown account")
        self.share(ada, self.shared["id"], bob.id, 400, role="boss", name="an unknown role")
        self.share(ada, self.shared["id"], bob.id, 400, tools=[], name="an empty list of tools")
        self.share(ada, self.shared["id"], bob.id, 400, tools=["x" * 300], name="a tool name that is too long")
        self.share(ada, self.shared["id"], bob.id, 400, role="manage", tools=["echo"], name="a manager with a list of tools")
        self.share(ada, self.shared["id"], "team:studio/design", 400, name="a team on a personal connection")
        # Silicons take shares only from their circle and from accounts they allowed.
        self.share(ada, self.shared["id"], rex.id, 403, "silicon_not_reachable", "a Silicon of somebody else")
        allow = self.want("works", "Bob allows Ada for his Silicon", "POST", f"{API}/allow", who=bob, body={"account": ada.id, "silicon": rex.id}).data or {}
        self.ok(allow["silicon"]["uuid"] == rex.uuid and allow["account"]["uuid"] == ada.uuid, "both are named")
        self.ok(len(self.want("works", "the Silicon reads its list", "GET", f"{API}/allow", who=rex).data or []) == 1, "Ada is on it")
        self.ok(len(self.want("works", "its custodian reads it too", "GET", f"{API}/allow?silicon={rex.id}", who=bob).data or []) == 1, "Ada is on it")
        for method, tail, body in (("GET", f"?silicon={rex.id}", NOTHING), ("POST", "", {"account": ada.id, "silicon": rex.id}), ("DELETE", f"/{ada.uuid}?silicon={rex.id}", NOTHING)):
            self.want("stranger", "not the list of somebody else's Silicon", method, f"{API}/allow{tail}", 403, who=ada, body=body)
        self.want("wrong", "Carbons have no list", "GET", f"{API}/allow", 400, "not_a_silicon", who=ada)
        self.want("wrong", "a Silicon does not allow itself", "POST", f"{API}/allow", 400, who=rex, body={"account": rex.uuid})
        self.share(ada, self.shared["id"], rex.id, name="now the share works")
        self.want("works", "the Silicon sees it", "GET", path, who=rex)
        self.ok((self.want("works", "take Ada off the list", "DELETE", f"{API}/allow/{ada.id}?silicon={rex.id}", who=bob).data or {}).get("deleted") is True, "she was on it")
        self.ok((self.want("works", "a second time", "DELETE", f"{API}/allow/{ada.id}?silicon={rex.id}", who=bob).data or {}).get("deleted") is False, "she is not any more")
        self.want("works", "take the access away", "DELETE", f"{path}/access/{rex.id}", who=ada)
        self.want("stranger", "it ends at once", "GET", path, 404, who=rex)
        # Tool switches win over access.
        self.share(ada, self.shared["id"], bob.id, name="Bob gets every tool")
        self.tool(bob, self.shared["id"], "write", {"value": "yes-" + self.tag}, name="now he may")
        self.want("works", "switch a tool off for Bob", "PUT", path + "/policies", who=ada, body={"tool": "write", "account": bob.id, "enabled": False})
        self.tool(bob, self.shared["id"], "write", {"value": "no"}, 403, "tool_disabled", "stranger", "it is off for him")
        switches = self.want("works", "read the switches", "GET", path + "/policies", who=bob).data or []
        self.ok([(s["tool"], s["enabled"]) for s in switches] == [("write", False)], "he sees his own")
        self.want("works", "switch it on again", "PUT", path + "/policies", who=ada, body={"tool": "write", "account": bob.id, "enabled": True})
        self.tool(bob, self.shared["id"], "write", {"value": "yes"}, name="it works again")
        self.want("wrong", "a switch without a tool", "PUT", path + "/policies", 400, who=ada, body={"tool": "", "enabled": True})
        self.share(ada, self.shared["id"], bob.id, role="manage", name="Bob becomes a manager")
        self.want("stranger", "a manager does not delete", "DELETE", path, 403, "owner_only", who=bob)
        self.share(ada, self.shared["id"], bob.id, name="and is none again")

    def provider_accounts(self):
        ada, bob = self.ada, self.bob
        c = self.keyed = self.connection(ada, "keyed", "/mcp/bearer", "shared")
        path = f"{API}/connections/{c['id']}/account"
        self.ok(c.get("status") == "authentication_required", "it waits for a sign-in")
        self.tool(ada, c["id"], "whoami", status=401, code="provider_authentication_required", case="wrong", name="a call without a provider account")
        self.ok((self.want("works", "no provider account yet", "GET", path, who=ada).data or {}).get("connected") is False, "it says so")
        for name, change in (("an unknown kind", {"kind": "password"}), ("an empty secret", {"secret": ""}), ("a secret with a line break", {"secret": "a\r\nX-Other: b"}), ("a secret that is too long", {"secret": "x" * 17000}), ("a header that is not ours to set", {"kind": "header", "header_name": "Host"})):
            self.want("wrong", "a provider account with " + name, "POST", path, 400, who=ada, body={"kind": "bearer", "secret": "made-up", **change})
        saved = self.want("works", "save the provider account", "POST", path, who=ada, body={"kind": "bearer", "secret": self.provider_token, "label": "Work"}).data or {}
        self.ok(saved.get("connected") is True and saved.get("label") == "Work", "it is connected")
        for copy in range(len(self.copies)):
            result = self.tool(ada, c["id"], "whoami", name="every copy can use it", copy=copy).data or {}
            self.ok(((result.get("result") or {}).get("structuredContent") or {}).get("account") == "provider-owner", "the call ran as the saved account")
        self.share(ada, c["id"], bob.id, name="Bob may use it")
        result = self.tool(bob, c["id"], "whoami", name="Bob uses Ada's account").data or {}
        self.ok(((result.get("result") or {}).get("structuredContent") or {}).get("account") == "provider-owner", "a shared account runs his call")
        seen = self.want("works", "Bob sees that it is connected", "GET", path, who=bob).data or {}
        self.ok(set(seen) == {"connected", "account", "connected_by", "label", "kind", "own_app", "sign_in_again"}, "and no secret")
        for method, body in (("POST", {"kind": "bearer", "secret": "bobs"}), ("DELETE", NOTHING)):
            self.want("stranger", "Bob changes no shared account", method, path, 403, who=bob, body=body)
        self.want("stranger", "nor starts a sign-in for it", "POST", path + "/authorize", 403, who=bob, body={})
        own = self.connection(ada, "own", "/mcp/bearer", "per-user", visibility="circle")
        path = f"{API}/connections/{own['id']}/account"
        self.want("works", "the Silicon saves its own", "POST", path, who=self.scout, body={"kind": "bearer", "secret": "fixture-silicon-token"})
        self.ok((self.want("works", "Ada has none", "GET", path, who=ada).data or {}).get("connected") is False, "accounts are not mixed up")
        self.ok((self.want("works", "the custodian sees her Silicon's", "GET", f"{path}?account={self.scout.id}", who=ada).data or {}).get("connected") is True, "it is connected")
        self.want("stranger", "but nobody else's", "GET", f"{path}?account={bob.id}", 403, who=ada)
        self.want("works", "and may disconnect it", "DELETE", f"{path}?account={self.scout.id}", who=ada)
        self.tool(self.scout, own["id"], "whoami", status=401, code="provider_authentication_required", case="wrong", name="it is gone at once")

    def calls(self):
        ada, bob, cid = self.ada, self.bob, self.private["id"]
        path = f"{API}/connections/{cid}/mcp"
        listed = self.want("works", "list the tools", "POST", path, who=ada, body={"method": "tools/list"}).data or {}
        tools = (listed.get("result") or {}).get("tools") or []
        self.ok([t["name"] for t in tools] == ["echo", "write", "whoami"] and all(t["enabled"] and t["approved"] for t in tools), "with their switches")
        for method, params, key in (("resources/list", {}, "resources"), ("resources/templates/list", {}, "resourceTemplates"), ("resources/read", {"uri": "fixture://readme"}, "contents"), ("prompts/list", {}, "prompts"),
                                    ("prompts/get", {"name": "summarize", "arguments": {"text": "a"}}, "messages"), ("completion/complete", {"ref": {"type": "ref/prompt", "name": "summarize"}, "argument": {"name": "text", "value": "a"}}, "completion")):
            data = self.want("works", method, "POST", path, who=ada, body={"method": method, "params": params}).data or {}
            self.ok(key in (data.get("result") or {}), method + " gives the service's answer")
        for name, body in (("an unknown method", {"method": "tools/destroy"}), ("no tool name", {"method": "tools/call", "params": {}}), ("parameters that are no object", {"method": "tools/list", "params": [1]}),
                           ("an empty idempotency key", {"method": "tools/list", "idempotency_key": ""}), ("an idempotency key that is too long", {"method": "tools/list", "idempotency_key": "x" * 256})):
            self.want("wrong", "a call with " + name, "POST", path, 400, "invalid_input", who=ada, body=body)
        # The live server answers these with 502 too. Callers go by the code.
        before = len(self.provider()["calls"])
        wrong = self.tool(ada, cid, "echo", {}, 502, "invalid_arguments", "wrong", "a tool without its required argument")
        self.ok(wrong.json and wrong.json["error"]["outcome_unknown"] is False and len(self.provider()["calls"]) == before, "it is clear that nothing happened, and the service was not called")
        # A result with files.
        done = self.tool(ada, cid, "nested", {"options": {"note": self.mark}}).data or {"call_id": "missing"}
        self.call = done["call_id"]
        shown = self.want("works", "look at the call", "GET", f"{API}/calls/{self.call}", who=ada).data or {}
        self.ok(shown.get("status") == "completed" and shown["tool_name"] == "nested" and shown["result"]["structuredContent"]["arguments"]["options"]["note"] == self.mark, "it has the result")
        calls = self.want("works", "list the calls", "GET", f"{API}/calls?connection_id={cid}", who=ada).data or []
        self.ok(self.call in [c["id"] for c in calls] and all(c["result"] is None for c in calls), "it is there, without the result")
        self.want("stranger", "somebody else's calls", "GET", f"{API}/calls", who=bob)
        self.want("stranger", "calls of a connection Bob cannot see", "GET", f"{API}/calls?connection_id={cid}", 404, who=bob)
        self.want("wrong", "calls of an unknown connection", "GET", f"{API}/calls?connection_id=nope", 404, who=ada)
        assets = self.want("works", "files of the result", "GET", f"{API}/calls/{self.call}/assets", who=ada).data or []
        image = next((a["index"] for a in assets if a["mime_type"] == "image/png"), 0)
        self.asset = image
        file = self.want("works", "download the picture", "GET", f"{API}/calls/{self.call}/assets/{image}", who=ada)
        self.ok(file.raw.startswith(b"\x89PNG") and file.headers["Content-Type"] == "image/png" and file.headers["Content-Disposition"].startswith("attachment"), "it is the picture, as a file")
        self.want("wrong", "a file that is not there", "GET", f"{API}/calls/{self.call}/assets/99", 404, who=ada)
        ticket = f"{API}/calls/{self.call}/assets/{image}/ticket"

        def link(who=ada, address=ticket, copy=0):
            data = self.want("works", "make a download link", "POST", address, who=who, copy=copy).data or {"url": "/missing"}
            return urlparse(data["url"]).path
        self.link = link
        used = link()
        file = self.want("works", "use it on the other copy, without a sign-in", "GET", used, copy=1)
        self.ok(file.raw.startswith(b"\x89PNG"), "it gives the picture")
        self.want("unsigned", "it works once", "GET", used, 404, "download_expired", copy=0)
        used = link()
        self.race("four downloads with one link", "GET", used, 404)
        self.old_link = (link(), time.monotonic())
        self.want("wrong", "a link for a file that is not there", "POST", f"{API}/calls/{self.call}/assets/99/ticket", 404, who=ada)
        # A tool that fails, a lost answer and a timeout.
        failed = self.tool(ada, cid, "fail").data or {}
        self.ok((failed.get("result") or {}).get("isError") is True, "a tool's own failure arrives as it is")
        lost = self.tool(ada, cid, "drop", {"value": "lost-" + self.tag}, 502, case="works", name="the service hangs up")
        self.ok(lost.json and lost.json["error"]["outcome_unknown"] is True, "nobody claims to know what happened")
        self.ok(sum(c["arguments"].get("value") == "lost-" + self.tag for c in self.provider()["calls"]) == 1, "the call was not repeated")
        late = self.tool(ada, cid, "slow", {"seconds": 3}, 502, "timeout", name="a call that takes too long", timeout_ms=300)
        self.ok(late.json and late.json["error"]["outcome_unknown"] is True, "it says that the outcome is unknown")
        # The same key at the same moment.
        key, value = "key-" + self.tag, "once-" + self.tag
        body = {"method": "tools/call", "params": {"name": "write", "arguments": {"value": value}}, "idempotency_key": key}
        replies = together(6, lambda n: self.send("POST", path, who=ada, copy=n, body=body))
        self.last = ("POST", path)
        ids = {r.data["call_id"] for r in replies if r.status == 200}
        self.ok(len(ids) == 1 and all(r.status == 200 or r.code == "operation_in_progress" for r in replies), "one key six times at the same moment: one call", str(sorted(r.status for r in replies)))
        self.shared_check("one key six times at the same moment")
        times = sum(c["arguments"].get("value") == value for c in self.provider()["calls"])
        self.ok(times == 1, "exactly one call reached the service", f"{times} calls")
        for copy in range(len(self.copies)):
            again = self.want("works", "the key gives the saved result", "POST", path, who=ada, body=body, copy=copy).data or {}
            self.ok(again.get("call_id") in ids, "it is the same call")
        self.want("wrong", "the key with another request", "POST", path, 409, "idempotency_conflict", who=ada, body={**body, "params": {"name": "write", "arguments": {"value": "other"}}})
        # A call that waits on one copy and is cancelled on the other.
        started = time.monotonic()
        waiting = self.pool.submit(self.send, "POST", path, who=ada, copy=0, body={"method": "tools/call", "params": {"name": "slow", "arguments": {"seconds": 10}}})
        running = until(lambda: next((c["id"] for c in self.send("GET", f"{API}/calls", who=ada, copy=1).data or [] if c["tool_name"] == "slow" and c["status"] == "running"), None))
        if self.ok(running, "the other copy sees the running call", "it never showed up"):
            self.want("stranger", "somebody else cancels it", "POST", f"{API}/calls/{running}/cancel", 404, who=bob, copy=1)
            stopped = self.want("works", "cancel it on the other copy", "POST", f"{API}/calls/{running}/cancel", who=ada, copy=1).data or {}
            self.ok(stopped.get("status") == "cancelled", "it is cancelled")
        answer = waiting.result()
        self.ok(answer.status == 502 and answer.code == "cancelled" and time.monotonic() - started < 6, "the caller hears it at once", f"{answer.status} {answer.code} after {time.monotonic() - started:.0f} s")

    def erased_results(self):
        """The result of a call goes with its connection and with the account it ran through. The call stays."""
        ada, bob = self.ada, self.bob

        def gone(who, call, name):
            shown = self.want("works", name, "GET", f"{API}/calls/{call}", who=who).data or {}
            self.ok(shown.get("result_expired") is True and shown.get("result") is None and shown.get("status") == "completed", "the call stays without its result")
            for method, tail in (("GET", "/assets"), ("GET", "/assets/0"), ("POST", "/assets/0/ticket")):
                self.want("works", "its files are erased", method, f"{API}/calls/{call}{tail}", 410, "result_expired", who=who)
        c = self.connection(ada, self.mark + "-gone")["id"]
        call = (self.tool(ada, c, "nested", {"options": {"note": self.mark}}).data or {"call_id": "missing"})["call_id"]
        link = self.link(ada, f"{API}/calls/{call}/assets/0/ticket")
        self.want("works", "delete the connection", "DELETE", f"{API}/connections/{c}", who=ada, copy=0)
        self.want("works", "a link from before, on the other copy", "GET", link, 410, "result_expired", copy=1)
        gone(ada, call, "a call of a deleted connection")
        self.want("stranger", "somebody else's erased call", "GET", f"{API}/calls/{call}", 404, who=bob)
        self.want("stranger", "nor its files", "GET", f"{API}/calls/{call}/assets", 404, who=bob)
        # The same with an account that is disconnected. The key of the call never runs it again.
        c = self.connection(ada, "erased", "/mcp/bearer", "shared")["id"]
        path, account = f"{API}/connections/{c}/mcp", {"kind": "bearer", "secret": self.provider_token}
        self.want("works", "save a provider account", "POST", f"{API}/connections/{c}/account", who=ada, body=account)
        self.share(ada, c, bob.id, name="Bob may use it")
        value = "erased-" + self.tag
        body = {"method": "tools/call", "params": {"name": "write", "arguments": {"value": value}}, "idempotency_key": value}
        mine = (self.want("works", "a call with a key", "POST", path, who=ada, body=body).data or {"call_id": "missing"})["call_id"]
        his = (self.tool(bob, c, "whoami").data or {"call_id": "missing"})["call_id"]
        self.want("works", "disconnect the account", "DELETE", f"{API}/connections/{c}/account", who=ada)
        gone(ada, mine, "a call through a disconnected account")
        gone(bob, his, "somebody else's call through it")
        self.want("works", "connect it again", "POST", f"{API}/connections/{c}/account", who=ada, body=account)
        for copy in range(len(self.copies)):
            self.want("works", "the key of an erased call", "POST", path, 410, "result_expired", who=ada, body=body, copy=copy)
        times = sum(call["arguments"].get("value") == value for call in self.provider()["calls"])
        self.ok(times == 1, "it is not sent again", f"{times} calls")
        self.want("works", "a new key runs it", "POST", path, who=ada, body={**body, "idempotency_key": value + "-2"})

    def hosts(self):
        ada, bob, path = self.ada, self.bob, f"{API}/hosts"
        made = self.want("works", "register a machine", "POST", path, who=ada, body={"name": self.mark + "-mac"}).data or {"host": {"id": "missing"}, "host_token": "missing"}
        self.host, token = made["host"]["id"], made["host_token"]
        self.host_token = token
        self.never.add(token)
        self.ok(token.startswith("mph_") and made["host"]["online"] is False, "its token is shown once")
        other = self.want("works", "a second one, of Bob", "POST", path, who=bob, body={"name": "bobs-mac"}).data
        self.ok(self.host in [h["id"] for h in self.want("works", "list machines", "GET", path, who=ada).data or []], "it is there")
        self.want("stranger", "somebody else's machines", "GET", path, who=bob)
        self.want("works", "look at one", "GET", f"{path}/{self.host}", who=ada)
        for name in ("", "a b", "x" * 81):
            self.want("wrong", "a machine with a bad name", "POST", path, 400, who=ada, body={"name": name})
        self.want("wrong", "a name twice", "POST", path, 409, who=ada, body={"name": self.mark + "-mac"})
        body = {"name": self.mark + "-local", "transport": "stdio", "host_id": self.host, "command": "/usr/local/bin/made-up", "args": ["--quiet"], "auth_mode": "none"}
        self.want("stranger", "a connection on somebody else's machine", "POST", f"{API}/connections", 404, who=bob, body=body)
        self.want("wrong", "a command without its full path", "POST", f"{API}/connections", 400, who=ada, body={**body, "command": "made-up"})
        local = self.local = (self.want("works", "a local connection", "POST", f"{API}/connections", who=ada, body=body).data or {"id": "missing"})["id"]
        self.tool(ada, local, "echo", {"message": "a"}, 503, "host_offline", "wrong", "its machine is not there")
        poll = f"{path}/{self.host}/poll"

        def daemon(capabilities=None, copy=0, host=self.host, key=token, registered=(local,)):
            return self.want("works", "the machine asks for work", "POST", f"{path}/{host}/poll", who=key, copy=copy, body={"registered_connections": list(registered), "capabilities": capabilities or {}})
        self.want("stranger", "a machine with another one's token", "POST", poll, 401, "host_authentication_required", who=other["host_token"], body={})
        self.want("stranger", "a person's token is no machine's", "POST", poll, 401, "host_authentication_required", who=ada, body={})
        self.want("wrong", "too many connections", "POST", poll, 400, who=token, body={"registered_connections": ["x"] * 2001})
        self.want("wrong", "running jobs that are none", "POST", poll, 400, who=token, body={"capabilities": {"active_job_ids": "all"}})

        def work(copy_of_host, copy_of_call, tool="echo"):
            """The machine waits on one copy; a call for it comes in on another."""
            waiting = self.pool.submit(daemon, copy=copy_of_host)
            until(lambda: (self.send("GET", f"{path}/{self.host}", who=ada).data or {}).get("online"))
            time.sleep(0.5)
            started = time.monotonic()
            call = self.pool.submit(self.tool, ada, local, tool, {"message": self.mark}, name="a call to a local tool", copy=copy_of_call)
            jobs = (waiting.result().data or {}).get("jobs") or []
            return jobs, call, time.monotonic() - started
        for turn in range(2 if self.two else 1):
            jobs, call, seconds = work(turn, turn + 1)
            if not self.ok(len(jobs) == 1 and seconds < 5, "the job reaches the machine at once", f"{len(jobs)} jobs after {seconds:.0f} s"):
                call.result()
                continue
            job = self.job = jobs[0]
            self.ok(set(job) == {"id", "connection_id", "method", "params", "timeout_ms", "expires_at", "actor"} and job["actor"]["uuid"] == ada.uuid and job["params"]["arguments"] == {"message": self.mark}, "it says who calls and what, and no command")
            result = f"{path}/{self.host}/jobs/{job['id']}"
            theirs = f"{path}/{other['host']['id']}/jobs/{job['id']}"
            for tail, answer in (("/progress", {"progress": 1}), ("/result", {"result": {}})):
                self.want("stranger", "another machine does not touch the job", "POST", theirs + tail, 403, who=other["host_token"], body=answer)
                self.want("stranger", "nor with this machine's address", "POST", result + tail, 401, who=other["host_token"], body=answer)
            self.want("works", "report progress", "POST", result + "/progress", who=token, body={"progress": {"percent": 50}})
            self.ok((self.want("works", "the caller sees it", "GET", f"{API}/calls/{job['id']}", who=ada).data or {}).get("progress") == {"percent": 50}, "50 percent")
            self.want("wrong", "progress that is too large", "POST", result + "/progress", 400, who=token, body={"progress": "x" * 70000})
            self.want("wrong", "neither a result nor an error", "POST", result + "/result", 400, who=token, body={})
            self.want("works", "hand in the result", "POST", result + "/result", who=token, body={"result": {"content": [{"type": "text", "text": "done"}]}})
            data = call.result().data or {}
            self.ok(data.get("result") == {"content": [{"type": "text", "text": "done"}]} and data.get("call_id") == job["id"], "the caller gets it")
        # Two pollers, one job.
        pollers = [self.pool.submit(daemon, copy=copy, capabilities={"max_concurrent_jobs": 4}) for copy in (0, 1)]
        time.sleep(1)
        call = self.pool.submit(self.tool, ada, local, "slow", {}, 502, "cancelled", "works", "a local call that is cancelled")
        first = next(concurrent.futures.as_completed(pollers)).result().data or {}
        if self.ok(len(first.get("jobs", [])) == 1, "one of two waiting machines gets the job", f"{len(first.get('jobs', []))} jobs"):
            job = first["jobs"][0]["id"]
            self.want("works", "cancel the local call", "POST", f"{API}/calls/{job}/cancel", who=ada)
            told = daemon({"active_job_ids": [job]}).data or {}
            self.ok(told.get("cancelled") == [job], "the machine is told to stop")
        call.result()
        # A quiet wait ends by itself after 20 seconds; it runs while the other checks go on.
        self.quiet = (pollers, time.monotonic())

    def sign_in_at_a_service(self):
        ada, bob = self.ada, self.bob
        c = self.signed = self.connection(ada, "signed", "/mcp/oauth", "per-user", visibility="circle")
        base = f"{API}/connections/{c['id']}/account"

        def begin(who, connection, copy=0, options=""):
            """Start a sign-in, open its page on one copy, and agree at the service."""
            data = self.want("works", "start a sign-in", "POST", f"{API}/connections/{connection}/account/authorize", who=who, body={}, copy=copy).data or {}
            address = urlparse(data.get("authorization_url", "/missing?state=missing"))
            return self.agree(address, copy, options)
        self.begin = begin
        callback, cookie, page = begin(ada, c["id"])
        self.ok(ada.id in page and "Continue" in page, "the page names the account")
        self.want("unsigned", "the callback in another browser", "GET", callback, 401, "authorization_expired")
        self.want("stranger", "a wrong cookie", "GET", callback, 401, "authorization_expired", headers={"Cookie": cookie.partition("=")[0] + "=guess"})
        done = self.want("works", "started on one copy, finished on the other", "GET", callback, headers={"Cookie": cookie}, copy=1)
        self.ok(b"Connected" in done.raw, "it says so")
        self.want("wrong", "the callback a second time", "GET", callback, 401, "authorization_expired", headers={"Cookie": cookie})
        self.want("unsigned", "a page for a sign-in that is over", "GET", "/oauth/start?state=" + urlparse(callback).query.partition("state=")[2].partition("&")[0], 401, "authorization_expired")
        for path in ("/oauth/start", "/oauth/callback"):
            self.want("wrong", "a made-up state", "GET", path + "?state=guess&code=guess", 401, "authorization_expired")
            missing = self.want("wrong", "no state", "GET", path, 400)
            self.ok(missing.shaped(), "the error has our shape", str(missing.headers.get("Content-Type")))
        for copy in range(len(self.copies)):
            who = self.tool(ada, c["id"], "whoami", name="every copy uses the sign-in", copy=copy).data or {}
            self.ok(((who.get("result") or {}).get("structuredContent") or {}).get("account") == "oauth-owner", "as the right account")
        callback, cookie, _ = begin(ada, c["id"])
        self.race("four callbacks of one sign-in", "GET", callback, 401, headers={"Cookie": cookie})
        callback, cookie, _ = begin(ada, c["id"])
        state = urlparse(callback).query.partition("state=")[2].partition("&")[0]
        self.want("wrong", "Ada says no at the service", "GET", f"/oauth/callback?state={state}&error=access_denied", 400, "provider_consent_denied", headers={"Cookie": cookie})
        self.tool(ada, c["id"], "whoami", name="her earlier sign-in still works")
        # These sign-ins end in 20 seconds, so the next call renews them. The service takes a renewal key once, and
        # from then on refuses the earlier sign-in. The second one's renewed sign-ins live only 20 seconds too, and
        # its renewal takes two seconds: whoever waited for it must use it, not renew once more.
        for account in ("oauth-carbon", "oauth-silicon"):
            self.renewal(c["id"], account)
        self.ok((self.want("works", "it still works afterwards", "GET", base, who=ada).data or {}).get("sign_in_again") is False, "nobody has to sign in again")
        self.want("wrong", "a sign-in for a connection that needs none", "POST", f"{API}/connections/{self.private['id']}/account/authorize", 403, who=ada, body={})
        self.want("stranger", "a sign-in for somebody else's connection", "POST", base + "/authorize", 404, who=bob, body={})
        self.ok((self.want("works", "disconnect it", "DELETE", base, who=ada).data or {}).get("disconnected") is True, "it is disconnected")

    def renewal(self, connection, account):
        before = len(self.provider()["oauth_exchanges"])
        callback, cookie, _ = self.begin(self.ada, connection, options=f"&fixture_token_lifetime=20&fixture_account={account}")
        self.want("works", "a sign-in that ends soon", "GET", callback, headers={"Cookie": cookie}, copy=1)
        path = f"{API}/connections/{connection}/mcp"
        replies = together(4, lambda n: self.send("POST", path, who=self.ada, copy=n, body={"method": "tools/call", "params": {"name": "whoami", "arguments": {}}}))
        self.last = ("POST", path)
        good = [r for r in replies if r.status == 200 and r.data["result"]["structuredContent"]["account"] == account]
        self.ok(len(good) == 4, f"four calls at the same moment while it is renewed ({account})", str([f"{r.status} {r.code or ''}".strip() for r in replies]))
        renewed = sum(e["grant_type"] == "refresh_token" for e in self.provider()["oauth_exchanges"][before:])
        self.ok(renewed == 1, f"it was renewed once ({account})", f"{renewed} renewals")
        self.shared_check(f"a sign-in is renewed once ({account})")

    def agree(self, address, copy, options=""):
        page = self.want("works", "the page before the service", "GET", f"{address.path}?{address.query}", copy=copy)
        cookie = page.headers.get("Set-Cookie", "").partition(";")[0]
        link = re.search(r"href='([^']+)'", page.raw.decode())
        if not link:
            return "/oauth/callback?state=missing", cookie, ""
        back = urlparse(self.standin("GET", html.unescape(link[1]) + options))
        return f"{back.path}?{back.query}", cookie, page.raw.decode()

    def service_catalog(self):
        ada, bob, rex, admin = self.ada, self.bob, self.rex, self.admin
        slug = self.mail = "mail-" + self.tag
        definition = {"slug": slug, "name": "Mail " + self.tag, "category": "Communication", "description": "Made-up mail", "auth": "none", "url": self.services + "/mcp/" + slug,
                      "permissions": [{"id": "read", "name": "Read", "tools": ["echo", "whoami"]}, {"id": "send", "name": "Send", "tools": ["write"]}], "ungrouped": ["slow"]}
        self.definition = definition
        address = f"{API}/admin/services/{slug}"
        self.want("stranger", "only admins add a service", "PUT", address, 403, "admins_only", who=ada, body=definition)
        saved = self.want("works", "an admin adds a service", "PUT", address, who=admin, body=definition).data or {}
        self.ok(saved.get("slug") == slug and saved.get("ready") is False, "it is not open yet")
        for name, change in (("no name", {"name": " "}), ("an unknown sign-in kind", {"auth": "magic"}), ("an address with a password", {"url": "https://a:b@example.com"}), ("a permission twice", {"permissions": definition["permissions"][:1] * 2}),
                             ("a description that is too long", {"description": "x" * 301}), ("a scope with a space", {"scopes": ["a b"]})):
            self.want("wrong", "a service with " + name, "PUT", address, 400, who=admin, body={**definition, **change})
        self.want("wrong", "a service with a bad short name", "PUT", f"{API}/admin/services/Bad%20Name", 400, who=admin, body=definition)
        self.want("wrong", "connect a service that is not open", "POST", f"{API}/services/{slug}/connect", 409, "service_not_ready", who=ada, body={})
        wish = self.want("works", "wait for it", "POST", f"{API}/service-requests", who=bob, body={"service": slug, "note": "Please"}).data or {}
        self.ok(wish.get("requested") is True, "Bob waits")
        overview = self.want("works", "the admin page", "GET", f"{API}/admin", who=admin).data or {}
        row = next((s for s in overview.get("services", []) if s["slug"] == slug), {})
        self.ok(row.get("waiting") == 1 and row["waiting_for"][0]["account"]["uuid"] == bob.uuid, "it shows who waits")
        self.want("stranger", "not for others", "GET", f"{API}/admin", 403, "admins_only", who=ada)
        self.want("stranger", "only admins answer", "POST", address + "/answer", 403, "admins_only", who=ada, body={"add": True})
        opened = self.want("works", "open it for everybody", "POST", address + "/answer", who=admin, body={"add": True, "note": "Here it is"}).data or {}
        self.ok(opened.get("ready") is True and opened.get("waiting") == 0, "nobody waits any more")
        self.want("wrong", "wait for a service that is open", "POST", f"{API}/service-requests", 409, "service_ready", who=bob, body={"service": slug})
        self.want("wrong", "answer for an unknown service", "POST", f"{API}/admin/services/nope/answer", 404, who=admin, body={"add": True})
        for copy in range(len(self.copies)):
            self.ok(any(s["slug"] == slug and s["ready"] for s in self.want("unsigned", "services are public", "GET", f"{API}/services", copy=copy).data or []), "the new one is listed")
        self.ok(any(s["slug"] == "gmail" for s in self.want("works", "the services", "GET", f"{API}/services", who=ada).data or []), "with the ones we ship")
        self.want("stranger", "the services of a new account", "GET", f"{API}/services", who=bob)
        self.ok([p["id"] for p in (self.want("works", "one service", "GET", f"{API}/services/{slug}", who=ada).data or {}).get("permissions", [])] == ["read", "send"], "with its permissions")
        self.want("unsigned", "one service is public", "GET", f"{API}/services/{slug}")
        self.want("stranger", "one service for anybody", "GET", f"{API}/services/{slug}", who=bob)
        self.own_servers()
        # A wish by name is private until an admin looks at it.
        wish = self.want("works", "wish for something new", "POST", f"{API}/service-requests", who=ada, body={"name": self.mark + " Things", "note": self.mark}).data or {"slug": "missing"}
        self.ok(wish.get("requested") is True and wish.get("ready") is False, "Ada waits for it")
        self.want("stranger", "somebody else's wish", "GET", f"{API}/services/{wish['slug']}", 404, "unknown_service", who=bob)
        self.want("stranger", "somebody else takes it back", "DELETE", f"{API}/service-requests/{wish['slug']}", who=bob)
        self.want(None, "Ada still waits", "GET", f"{API}/services/{wish['slug']}", who=ada)
        self.want("stranger", "nobody waits for a hidden wish", "POST", f"{API}/service-requests", 404, "unknown_service", who=bob, body={"service": wish["slug"]})
        for name, body in (("neither service nor name", {}), ("a name that is too long", {"name": "x" * 61}), ("an unknown service", {"service": "nope"}), ("a note that is too long", {"name": "New", "note": "x" * 2001})):
            self.want("wrong", "a wish with " + name, "POST", f"{API}/service-requests", (400, 404), who=ada, body=body)
        self.want("works", "take the wish back", "DELETE", f"{API}/service-requests/{wish['slug']}", who=ada)
        self.want("wrong", "it is gone", "GET", f"{API}/services/{wish['slug']}", 404, who=ada)
        # The OAuth apps of providers.
        issuer = f"https://issuer-{self.tag}.example"
        secret = "client-secret-" + self.tag
        self.never.add(secret)
        body = {"issuer": issuer, "client_id": "client-" + self.tag, "client_secret": secret}
        self.want("stranger", "only admins save an OAuth app", "PUT", f"{API}/admin/apps", 403, "admins_only", who=ada, body=body)
        self.want("works", "save an OAuth app", "PUT", f"{API}/admin/apps", who=admin, body=body)
        row = next((a for a in (self.want("works", "the admin page shows it", "GET", f"{API}/admin", who=admin).data or {}).get("apps", []) if a["issuer"] == issuer), {})
        self.ok(row.get("client_id") == body["client_id"] and row.get("has_secret") is True, "without its secret")
        for name, change in (("no issuer", {"issuer": "nonsense"}), ("an issuer over plain HTTP", {"issuer": "http://issuer.example"}), ("no client", {"client_id": " "}), ("a client that is too long", {"client_id": "x" * 2049})):
            self.want("wrong", "an OAuth app with " + name, "PUT", f"{API}/admin/apps", 400, who=admin, body={**body, **change})
        self.want("stranger", "only admins delete one", "DELETE", f"{API}/admin/apps?issuer={issuer}", 403, "admins_only", who=ada)
        self.want("wrong", "delete without saying which", "DELETE", f"{API}/admin/apps", 400, who=admin)
        self.want("works", "delete it", "DELETE", f"{API}/admin/apps?issuer={issuer}", who=admin)
        self.ok(not any(a["issuer"] == issuer for a in (self.want("works", "it is gone", "GET", f"{API}/admin", who=admin).data or {}).get("apps", [])), "the page does not show it")

    def own_servers(self):
        """A service where every customer has their own server: its address has a * for the customer's part."""
        ada, bob, admin, slug = self.ada, self.bob, self.admin, "crm-" + self.tag
        base = self.services + "/mcp/oauth/"
        definition = {"slug": slug, "name": "CRM " + self.tag, "description": "Made-up CRM", "category": "Business", "auth": "oauth", "url": base + "*/tools", "setup": {"url": "https://crm.example/apps", "steps": ["Make an app", "Copy its id"]}}
        for name, change in (("a * for the host", {"url": "https://*/mcp"}), ("a * inside a name", {"url": "https://crm.example/x*/mcp"}), ("two *", {"url": "https://crm.example/*/a/*/mcp"}),
                             ("a * at the end", {"url": "https://crm.example/*"}), ("a * and no sign-in", {"auth": "none"}), ("a * and an app of ours", {"needs_app": True})):
            self.want("wrong", "a service with " + name, "PUT", f"{API}/admin/services/{slug}", 400, who=admin, body={**definition, **change})
        self.want("works", "a service with a * in its address", "PUT", f"{API}/admin/services/{slug}", who=admin, body=definition)
        shown = self.want("works", "look at it", "GET", f"{API}/services/{slug}", who=ada).data or {}
        self.ok(shown.get("ready") is False and shown.get("own_app") is True and shown.get("address") == definition["url"] and shown.get("steps") == definition["setup"]["steps"], "it says what the address looks like and how to get it")
        self.want("wrong", "nobody has to wait for it", "POST", f"{API}/service-requests", 409, "service_ready", who=ada, body={"service": slug})
        path, mine = f"{API}/services/{slug}/connect", {"client_id": "customer-" + self.tag, "url": base + "acme/tools"}
        for name, body in (("nothing", {}), ("no address", {"client_id": "a"}), ("no app", {"url": mine["url"]}), *((f"the address part {part!r}", {**mine, "url": f"{base}{part}/tools"}) for part in ("", "..", "acme/../x", "a%2fb", "a?b", "a#b", "*")),
                           ("another host", {**mine, "url": "https://crm.example/mcp/oauth/acme/tools"})):
            self.want("wrong", "connect it with " + name, "POST", path, 400, "own_server_needed", who=ada, body=body)
        self.want("wrong", "an address for a service that has one", "POST", f"{API}/services/{self.mail}/connect", 400, who=ada, body={"url": mine["url"]})
        made = self.want("works", "connect the own server", "POST", path, who=ada, body=mine).data or {"connection": {"id": "missing"}, "authorization_url": "/missing?state=missing"}
        cid = made["connection"]["id"]
        self.ok(made["connection"].get("service") == slug and made["connection"].get("url") == mine["url"], "it is a connection to the own address")
        callback, cookie, _ = self.agree(urlparse(made["authorization_url"]), 0)
        self.want("works", "sign in there, finished on the other copy", "GET", callback, headers={"Cookie": cookie}, copy=1)
        self.tool(ada, cid, "whoami", name="use the own server")
        self.ok(any(r["path"] == urlparse(mine["url"]).path for r in self.provider()["requests"]), "the call went to the own address")
        again = self.want("works", "the same address again", "POST", path, who=ada, body=mine).data or {"connection": {}}
        self.ok(again["connection"].get("id") == cid, "is the same connection")
        other = self.want("works", "another address", "POST", path, who=ada, body={**mine, "url": base + "acme/test/tools"}).data or {"connection": {"id": cid}}
        self.ok(other["connection"]["id"] != cid, "is another connection")
        self.want("stranger", "somebody else's own server", "GET", f"{API}/connections/{cid}", 404, who=bob)

    def requests(self):
        ada, bob, rex, scout, slug, path = self.ada, self.bob, self.rex, self.scout, self.mail, f"{API}/requests"
        status = f"{API}/services/{slug}/status?from={ada.id}"
        self.ok((self.want("works", "has Ada connected it?", "GET", status, who=rex).data or {}).get("connected") is False, "not yet")
        self.want("stranger", "Carbons do not ask about others", "GET", status, 403, "silicons_only", who=bob)
        self.want("wrong", "a Carbon without naming whose", "GET", f"{API}/services/{slug}/status", 400, who=bob)
        self.want("wrong", "about an unknown account", "GET", f"{API}/services/{slug}/status?from=c:nobody", 404, "unknown_account", who=rex)
        body = {"service": slug, "from": ada.id, "permissions": ["read", "send"], "reason": "Sort the mail"}
        replies = self.race("one question four times", "POST", path, 409, who=rex, body=body)
        asked = next((r.data for r in replies if r.status == 200), {"id": "missing"})
        one = f"{path}/{asked['id']}"
        self.ok(asked.get("status") == "pending" and [t["tool"] for t in asked.get("tools", [])] == ["group:read", "group:send"], "it waits for an answer")
        self.ok(any(r["id"] == asked["id"] and r["can_decide"] for r in self.want("works", "Ada sees it", "GET", path, who=ada).data or []), "she can answer")
        self.want("stranger", "somebody else's question", "GET", one, 404, who=bob)
        self.want("stranger", "somebody else answers it", "POST", one + "/decision", 404, who=bob, body={"decisions": {"group:read": True}})
        self.want("stranger", "the one who asked answers it", "POST", one + "/decision", 403, who=rex, body={"decisions": {"group:read": True}})
        self.want("stranger", "somebody else takes it back", "DELETE", one, 404, who=bob)
        self.want("stranger", "nor does the one who was asked", "DELETE", one, 403, who=ada)
        self.want("wrong", "allow it before the service is connected", "POST", one + "/decision", 409, "service_not_connected", who=ada, body={"decisions": {"group:read": True}})
        made = together(4, lambda n: self.send("POST", f"{API}/services/{slug}/connect", who=ada, copy=n, body={}))
        self.last = ("POST", f"{API}/services/{slug}/connect")
        ids = {r.data["connection"]["id"] for r in made if r.status == 200}
        self.ok(len(ids) == 1 and all(r.status == 200 for r in made), "connect a service four times at the same time: one connection", f"{len(ids)} connections, {sorted(r.status for r in made)}")
        self.shared_check("a service is connected once")
        cid = next(iter(ids), "missing")
        data = self.want("works", "connect it again", "POST", f"{API}/services/{slug}/connect", who=ada, body={}).data or {"connection": {}}
        self.ok(data["connection"].get("id") == cid and data.get("authorization_url") is None and data["connection"].get("service") == slug, "the same one, ready to use")
        data = self.want("works", "connect one more account", "POST", f"{API}/services/{slug}/connect", who=ada, body={"another": True}).data or {"connection": {"id": cid}}
        self.ok(data["connection"]["id"] != cid, "another one")
        self.want("stranger", "connect it for somebody else's organization", "POST", f"{API}/services/{slug}/connect", 403, who=bob, body={"owner": "organization:studio"})
        self.want("works", "delete the second", "DELETE", f"{API}/connections/{data['connection']['id']}", who=ada)
        self.want("wrong", "an answer about nothing", "POST", one + "/decision", 400, who=ada, body={"decisions": {}})
        self.want("wrong", "an answer about something else", "POST", one + "/decision", 400, who=ada, body={"decisions": {"group:delete": False}})
        self.want("wrong", "a note that is too long", "POST", one + "/decision", 400, who=ada, body={"decisions": {"group:read": True}, "note": "x" * 1001})
        self.want("wrong", "allow and refuse for ever", "POST", one + "/decision", 400, who=ada, body={"decisions": {"group:read": True}, "block": True})
        self.race("four answers to one question", "POST", one + "/decision", 409, who=ada, body={"decisions": {"group:read": True, "group:send": False}, "note": "Reading only"})
        answer = self.want("works", "Rex reads the answer", "GET", one, who=rex).data or {}
        self.ok(answer.get("status") == "partly_approved" and answer.get("connection_id") == cid and answer.get("note") == "Reading only", "he may read")
        self.tool(rex, cid, "whoami", name="he uses what he was allowed")
        self.tool(rex, cid, "write", {"value": "no"}, 403, "permission_required", "stranger", "and nothing else")
        self.ok((self.want("works", "the status shows it", "GET", status, who=rex).data or {}).get("allowed_tools") == ["echo", "whoami"], "his two tools")
        self.want("wrong", "take an answered question back", "DELETE", one, 409, "request_closed", who=rex)
        for name, change in (("an unknown service", {"service": "nope"}), ("an unknown permission", {"permissions": ["fly"]}), ("no reason", {"reason": " "}), ("a reason that is too long", {"reason": "x" * 1001}), ("a service and tools", {"tools": ["echo"]}), ("yourself", {"from": rex.uuid})):
            self.want("wrong", "ask with " + name, "POST", path, (400, 404), who=rex, body={**body, **change})
        # Ask for single tools of a connection in the own circle.
        found = next((c for c in self.want("works", "what a Silicon can ask for", "GET", f"{API}/requestable", who=scout).data or [] if c["id"] == self.private["id"]), {})
        self.ok({t["name"] for t in found.get("tools", [])} >= {"echo", "write"} and found.get("allowed_tools") == [], "its custodian's connection, with its tools")
        self.want("stranger", "somebody else finds nothing", "GET", f"{API}/requestable", who=bob)
        ask = {"connection": self.private["id"], "tools": ["echo"], "reason": "To say " + self.mark}
        self.want("stranger", "ask for a hidden connection", "POST", path, 404, who=bob, body=ask)
        self.want("wrong", "ask for a tool that is not there", "POST", path, 400, who=scout, body={**ask, "tools": ["fly"]})
        self.request = (self.want("works", "ask for a tool", "POST", path, who=scout, body=ask).data or {"id": "missing"})["id"]
        self.want("stranger", "somebody else's questions", "GET", path, who=bob)
        self.want("works", "take it back", "DELETE", f"{path}/{self.request}", who=scout)
        refused = (self.want("works", "ask again", "POST", path, who=scout, body=ask).data or {"id": "missing"})["id"]
        self.want("works", "no, and never again", "POST", f"{path}/{refused}/decision", who=ada, body={"decisions": {"echo": False}, "block": True})
        self.want("stranger", "she takes no more questions", "POST", path, 403, "requests_refused", who=scout, body=ask)
        self.share(ada, self.private["id"], scout.id, tools=["echo"], name="she can still give access herself")
        self.request = (self.want("works", "and then he may ask again", "POST", path, who=scout, body={**ask, "tools": ["write"]}).data or {"id": "missing"})["id"]

    def directory(self):
        ada, bob, admin, path = self.ada, self.bob, self.admin, f"{API}/directory"
        body = {"name": "Library " + self.mark, "description": "A made-up library for this test", "category": "Books", "source_url": "https://library.example/docs",
                "template": {"transport": "http", "url": self.services + "/mcp/public", "auth_mode": "none"}}
        entry = self.want("works", "add an entry", "POST", path, who=ada, body=body).data or {"id": "missing", "version": 0}
        self.entry, one = entry["id"], f"{path}/{entry['id']}"
        self.ok(entry.get("source") == "personal" and entry.get("can_manage") is True and entry["version"] == 1, "it is hers")
        self.ok((self.want("works", "read it", "GET", one, who=ada).data or {}).get("template") == {**body["template"], "command": None, "args": []}, "with its setup")
        self.ok(self.entry in [e["id"] for e in self.want("works", "search", "GET", f"{path}?q={self.mark}", who=ada).data or []], "the search finds it")
        self.want("stranger", "somebody else's directory", "GET", f"{path}?q=library", who=bob)
        self.want("wrong", "a search that is too long", "GET", f"{path}?q={'x' * 300}", 400, who=ada)
        for name, change in (("no name", {"name": " "}), ("a name that is too long", {"name": "x" * 129}), ("a link with a password", {"source_url": "https://a:b@example.com"}), ("a key in the command", {"template": {"transport": "stdio", "command": "/bin/x", "args": ["--api-key=1"], "auth_mode": "none"}}),
                             ("an unknown transport", {"template": {"transport": "smoke", "auth_mode": "none"}})):
            self.want("wrong", "an entry with " + name, "POST", path, 400, who=ada, body={**body, **change})
        changed = self.want("works", "change it", "PUT", one, who=ada, body={"input": {**body, "category": "Reading"}, "version": 1}).data or {}
        self.ok(changed.get("version") == 2 and changed.get("category") == "Reading", "the version counts up")
        self.want("wrong", "an old version", "PUT", one, 409, "revision_conflict", who=ada, body={"input": body, "version": 1})
        self.race("four edits of one version", "PUT", one, 409, who=ada, body={"input": body, "version": 2})
        # A second entry that Bob gets to see and that becomes public.
        body["name"] = "Open library " + self.tag
        open_ = self.want("works", "add another entry", "POST", path, who=ada, body=body).data or {"id": "missing"}
        two = f"{path}/{open_['id']}"
        self.ok((self.want("works", "share it", "POST", two + "/access", who=ada, body={"account": bob.id}).data or {}).get("account", {}).get("uuid") == bob.uuid, "with Bob")
        self.ok(len(self.want("works", "who sees it", "GET", two + "/access", who=ada).data or []) == 1, "Bob does")
        self.ok((self.want("works", "Bob reads it", "GET", two, who=bob).data or {}).get("can_manage") is False, "he only reads it")
        for method, tail, content in (("PUT", "", {"input": body, "version": 1}), ("DELETE", "", NOTHING), ("GET", "/access", NOTHING), ("POST", "/access", {"account": bob.id}), ("POST", "/release", {}), ("DELETE", "/release", NOTHING), ("DELETE", f"/access/{bob.uuid}", NOTHING)):
            self.want("stranger", "a reader changes nothing", method, two + tail, 403, who=bob, body=content)
        self.want("wrong", "share it with yourself", "POST", two + "/access", 400, who=ada, body={"account": ada.uuid})
        self.want("stranger", "share it with a closed Silicon", "POST", two + "/access", 403, "silicon_not_reachable", who=ada, body={"account": self.rex.uuid})
        self.want("works", "stop sharing", "DELETE", f"{two}/access/{bob.id}", who=ada)
        self.want("stranger", "it ends at once", "GET", two, 404, who=bob)
        bare = self.want("works", "an entry without a setup", "POST", path, who=ada, body={"name": "Bare " + self.tag}).data or {"id": "missing"}
        self.want("wrong", "it cannot be released", "POST", f"{path}/{bare['id']}/release", 400, who=ada, body={})
        self.want("works", "ask for a public release", "POST", two + "/release", who=ada, body={"message": "Please"})
        self.want("wrong", "ask twice", "POST", two + "/release", 409, "review_pending", who=ada, body={})
        self.ok(any(e["id"] == open_["id"] and e["release"]["status"] == "requested" for e in self.want("works", "what waits for review", "GET", f"{API}/reviews", who=admin).data or []), "it waits")
        self.want("stranger", "only admins see that", "GET", f"{API}/reviews", 403, "admins_only", who=ada)
        self.want("stranger", "only admins decide", "POST", two + "/review", 403, "admins_only", who=ada, body={"approve": True, "version": 1})
        self.want("wrong", "a review of another version", "POST", two + "/review", 409, "revision_conflict", who=admin, body={"approve": True, "version": 7})
        self.want("wrong", "a no without a reason", "POST", two + "/review", 400, who=admin, body={"approve": False, "version": 1})
        self.ok((self.want("works", "approve it", "POST", two + "/review", who=admin, body={"approve": True, "version": 1}).data or {}).get("live") is True, "it is public")
        public = next((e for e in self.want("works", "the public catalog", "GET", f"{API}/catalog").data or [] if e["id"] == open_["id"]), {})
        self.ok(public.get("source") == "public" and public["owner"]["uuid"] == "" and "release" not in public, "it shows the entry without Ada's permanent id")
        self.want("unsigned", "the catalog is public", "GET", f"{API}/catalog")
        self.want("works", "one of its entries", "GET", f"{API}/catalog/{open_['id']}")
        self.want("unsigned", "a personal entry is not in it", "GET", f"{API}/catalog/{self.entry}", 404)
        self.want("works", "take it out again", "DELETE", two + "/release", who=ada)
        self.want("wrong", "it is out", "GET", f"{API}/catalog/{open_['id']}", 404)
        self.ok((self.want("works", "delete it", "DELETE", two, who=ada).data or {}).get("deleted") is True, "it is deleted")
        self.want("wrong", "it is gone", "GET", two, 404, who=ada)

    def people(self):
        ada, bob, path = self.ada, self.bob, f"{API}/contacts"
        contact = {"id": bob.id, "name": self.mark + " friend", "trust": 172}
        self.want("wrong", "save a contact before Contacts is connected", "POST", path, 403, "contacts_not_connected", who=ada, body=contact)
        self.ok((self.want("works", "connect Contacts", "PUT", path + "/connection", who=ada, body={"enabled": True}).data or {}).get("connected") is True, "it is connected")
        saved = self.want("works", "save a contact", "POST", path, who=ada, body=contact).data or {}
        self.ok(saved.get("trust") == 172 and saved.get("uuid") == bob.uuid, "it is Bob")
        for name, change in (("no trust", {"trust": 0}), ("too much trust", {"trust": 300}), ("no name", {"name": " "}), ("a name that is too long", {"name": "x" * 201}), ("yourself", {"id": ada.uuid})):
            self.want("wrong", "a contact with " + name, "POST", path, (400, 422), who=ada, body={**contact, **change})
        found = self.want("works", "find people", "GET", f"{API}/people?q={self.mark}", who=ada).data or {}
        self.ok(found.get("connected") is True and [p["uuid"] for p in found["items"]] == [bob.uuid], "by the name she gave")
        self.ok({p["uuid"] for p in (self.want("works", "her people without the address book", "GET", f"{API}/people?kind=silicon", who=ada).data or {}).get("items", [])} >= {self.scout.uuid}, "her own Silicon is there")
        self.want("stranger", "somebody else's people", "GET", f"{API}/people", who=bob)
        self.want("wrong", "a search with a wrong switch", "GET", f"{API}/people?saved=maybe", 400, who=ada)
        self.ok((self.want("works", "find one by id", "GET", f"{API}/people/resolve?q={bob.id}", who=ada).data or {}).get("display_name") == contact["name"], "with her name for him")
        self.want("wrong", "an unknown one", "GET", f"{API}/people/resolve?q=c:nobody", 404, "unknown_account", who=ada)
        self.want("wrong", "no id", "GET", f"{API}/people/resolve", 400, who=ada)
        self.photo = str(uuid.uuid4())
        self.standin("PUT", self.near + "/fixture/contact", {"owner": ada.uuid, "uuid": bob.uuid, "photo_id": self.photo})
        self.ok(self.want("works", "a contact's photo", "GET", f"{path}/photos/{self.photo}", who=ada).raw.startswith(b"\x89PNG"), "it is the picture")
        self.want("stranger", "a photo without an address book", "GET", f"{path}/photos/{self.photo}", 403, who=bob)
        self.want("works", "Bob connects his", "PUT", path + "/connection", who=bob, body={"enabled": True})
        self.want("stranger", "a photo from somebody else's", "GET", f"{path}/photos/{self.photo}", 404, who=bob)
        self.standin("PUT", self.near + "/fixture/down", {"name": "contacts", "down": True})
        self.want("works", "Contacts does not answer", "GET", f"{API}/people", 503, "contacts_unavailable", who=ada)
        self.want(None, "everything else goes on", "GET", f"{API}/connections", who=ada)
        self.standin("PUT", self.near + "/fixture/down", {"name": "contacts", "down": False})
        self.want("works", "Bob disconnects his again", "PUT", path + "/connection", who=bob, body={"enabled": False})

    def tings(self):
        who, path = self.account("carbon", "tina"), f"{API}/notifications/subscription"
        for method, expected in (("GET", False), ("POST", True), ("GET", True), ("DELETE", False), ("GET", False), ("DELETE", False)):
            data = self.want("works", "Tings on and off", method, path, who=who).data or {}
            self.ok(data.get("subscribed") is expected and data.get("manage_url"), f"{method} says {'on' if expected else 'off'}")

    def reports(self):
        path = f"{API}/reports"
        data = self.want("works", "report a bug", "POST", path, who=self.ada, body={"message": "It is slow", "pr": "https://github.com/teamofsilicons/silicon-connect/pull/1"}).data or {}
        self.ok(data.get("id") and data.get("status") == "delivery_pending", "it is saved, and the admin gets a Ting")
        for name, body in (("nothing in it", {"message": " "}), ("too much in it", {"message": "x" * 17000}), ("a key in it", {"message": "whsec" + "_abc"}), ("a wrong link", {"message": "a", "pr": "https://example.com/pull/1"}), ("an unknown field", {"message": "a", "x": 1})):
            self.want("wrong", "a report with " + name, "POST", path, (400, 422), who=self.ada, body=body)

    def organizations(self):
        alice, ben, lead = (self.account("carbon", name + ".studio") for name in ("alice", "ben", "lead"))
        other = self.account("carbon", "zoe.elsewhere")
        for who, role in ((alice, "admin"), (ben, "member"), (lead, "team_admin")):
            self.role(who, role)
        path, connections = f"{API}/organizations", f"{API}/connections"
        mine = self.want("works", "my organizations", "GET", path, who=alice).data or {}
        self.ok([o["org_id"] for o in mine.get("organizations", [])] == ["studio"] and len(mine["share_targets"]) == 2, "Alice is in one")
        none = self.want("stranger", "a personal account", "GET", path, who=self.ada).data or {}
        self.ok(none.get("organizations") == [], "is in none")
        self.ok(ben.uuid in [m["uuid"] for m in (self.want("works", "who is in it", "GET", path + "/studio", who=alice).data or {}).get("members", [])], "Ben is")
        for who in (self.ada, other):
            self.want("stranger", "not for people outside", "GET", path + "/studio", 404, who=who)
        self.want("wrong", "an unknown organization", "GET", path + "/nope", 404, who=alice)
        org = {"owner": "organization:studio", "visibility": "organization:studio"}
        crm = self.connection(alice, "crm", description="Work of the studio", **org)
        self.ok((crm.get("owner") or {}).get("kind") == "organization" and crm.get("access") == "group_manager", "it belongs to the organization")
        self.ok((self.want("works", "a member sees it", "GET", f"{connections}/{crm['id']}", who=ben).data or {}).get("access") == "group_member", "as a member")
        for who in (self.ada, other):
            self.want("stranger", "nobody outside does", "GET", f"{connections}/{crm['id']}", 404, who=who)
        body = {"name": "x", "transport": "http", "url": self.services + "/mcp/public", "auth_mode": "none"}
        for who, owner in ((ben, "organization:studio"), (lead, "organization:studio"), (other, "organization:studio"), (alice, "organization:elsewhere"), (self.ada, "organization:studio")):
            self.want("stranger", "only its admins add one", "POST", connections, 403, who=who, body={**body, "owner": owner})
        team = self.connection(lead, "team", owner="team:studio/design")
        self.want("works", "the organization's admin manages it", "PATCH", f"{connections}/{team['id']}", who=alice, body={"description": "For the team"})
        self.want("stranger", "a member who was not invited", "GET", f"{connections}/{team['id']}", 404, who=ben)
        self.want("wrong", "somebody from outside cannot be invited", "POST", f"{connections}/{team['id']}/access", 400, who=lead, body={"account": self.bob.uuid})
        self.share(lead, team["id"], "team:studio/design", name="the whole team is")
        self.want("works", "now Ben sees it", "GET", f"{connections}/{team['id']}", who=ben)
        # Work goes on in another copy than the one that Ben's sign-in came to.
        done = self.tool(ben, crm["id"], "nested", {"options": {}}, name="Ben works with it").data or {"call_id": "missing"}
        self.want("works", "his result", "GET", f"{API}/calls/{done['call_id']}", who=ben)
        self.want("stranger", "is his alone", "GET", f"{API}/calls/{done['call_id']}", 404, who=alice)
        link = self.link(ben, f"{API}/calls/{done['call_id']}/assets/0/ticket", copy=0)
        self.want("works", "a download link for work, used on the other copy", "GET", link, copy=1)
        signed = self.connection(alice, "office", "/mcp/oauth", "shared", **org)
        callback, cookie, _ = self.begin(alice, signed["id"], copy=0)
        self.want("works", "sign in for the organization, finished on the other copy", "GET", callback, headers={"Cookie": cookie}, copy=1)
        who = self.tool(ben, signed["id"], "whoami", name="Ben uses the organization's sign-in").data or {}
        self.ok(((who.get("result") or {}).get("structuredContent") or {}).get("account") == "oauth-owner", "it is the shared account")
        host = self.want("works", "a machine for work", "POST", f"{API}/hosts", who=alice, body={"name": "office"}).data or {"host": {"id": "missing"}, "host_token": "missing"}
        self.never.add(host["host_token"])
        local = (self.want("works", "a local tool of the organization", "POST", connections, who=alice, body={"name": "press-" + self.tag, "transport": "stdio", "host_id": host["host"]["id"], "command": "/bin/made-up", "auth_mode": "none", **org}).data or {"id": "missing"})["id"]
        poll = f"{API}/hosts/{host['host']['id']}"
        waiting = self.pool.submit(self.send, "POST", poll + "/poll", who=host["host_token"], copy=0, body={"registered_connections": [local]})
        until(lambda: (self.send("GET", poll, who=alice).data or {}).get("online"))
        time.sleep(0.5)
        call = self.pool.submit(self.tool, ben, local, "press", name="Ben calls it on the other copy", copy=1)
        jobs = (waiting.result().data or {}).get("jobs") or []
        if self.ok(len(jobs) == 1 and jobs[0]["actor"]["uuid"] == ben.uuid, "the machine gets Ben's job", f"{len(jobs)} jobs"):
            self.want("works", "and answers", "POST", f"{poll}/jobs/{jobs[0]['id']}/result", who=host["host_token"], body={"result": {"content": []}}, copy=0)
        call.result()
        # Leaving the organization ends everything at once.
        self.role(ben, "")
        for address in (f"{connections}/{crm['id']}", f"{API}/calls/{done['call_id']}", path + "/studio"):
            self.want("stranger", "Ben left", "GET", address, 404, who=ben)
        self.standin("PUT", self.near + "/fixture/down", {"name": "organizations", "down": True})
        self.want("works", "Organizations does not answer", "GET", path, 503, "organizations_unavailable", who=alice)
        self.want(None, "personal accounts go on", "GET", f"{API}/me", who=self.ada)
        self.standin("PUT", self.near + "/fixture/down", {"name": "organizations", "down": False})

    def website(self, who, secret=None, age=0, token=None):
        """The headers that only the website's server can add: it signs the caller's sign-in with the app secret."""
        stamp = str(int(time.time()) - age)
        signature = hmac.new((secret or self.app_secret).encode(), f"{stamp}.{token or who.token}".encode(), hashlib.sha256).hexdigest()
        return {"X-Connect-Timestamp": stamp, "X-Connect-Signature": "v1=" + signature}

    def confirmations(self):
        """A service asks a person before a tool runs. The call waits; a yes on the website sends it once."""
        ada, bob, scout, path = self.ada, self.bob, self.scout, f"{API}/confirmations"
        desk = self.connection(ada, "asking", "/mcp/asking", visibility="circle")["id"]

        def ran(to):
            return [call["answer"] for call in self.provider()["calls"] if call["account"] == "asking" and call["arguments"]["to"] == to]

        def ask(who, to, tool="trash_message", connection=desk, copy=None, **more):
            """A call that has to wait. The message ends with the address of its page, and that with the call's id."""
            reply = self.tool(who, connection, tool, {"to": to}, 409, "confirmation_required", name="a call that needs a confirmation", copy=copy, **more)
            if reply.code != "confirmation_required":
                return "missing"
            self.ok(reply.json["error"]["outcome_unknown"] is False, "nothing happened yet, and it says so")
            return reply.json["error"]["message"].rsplit("/", 1)[1]

        def answer(who, call, choice="ALLOW_ONCE", status=200, code=None, case="works", name="answer on the website", copy=None, headers=None):
            return self.want(case, name, "POST", f"{path}/{call}", status, code, who=who, body={"choice": choice}, headers=self.website(who) if headers is None else headers, copy=copy)
        # Asked on one copy, answered on the other.
        to, key = self.mark + "@example.com", {"idempotency_key": "confirm-" + self.tag}
        call = ask(scout, to, copy=0, **key)
        self.ok(ask(scout, to, copy=1, **key) == call, "the same call again is the same question")
        self.ok((self.want("works", "the caller looks at it", "GET", f"{API}/calls/{call}", who=scout).data or {}).get("status") == "awaiting_confirmation" and ran(to) == [], "it waits, and the service did nothing")
        for copy in range(len(self.copies)):
            listed = self.want("works", "open questions", "GET", path, who=ada, copy=copy).data or []
            self.ok([q["id"] for q in listed if q["caller"]["uuid"] == scout.uuid] == [call], "Ada can answer it")
        question = self.want("works", "one question", "GET", f"{path}/{call}", who=ada).data or {}
        self.ok(question.get("open") is True and to in question["message"] and question["arguments"] == {"to": to} and question["tool"] == "trash_message", "it shows the service's words and what the call sends")
        self.ok([(c["value"], c["effect"]) for c in question.get("choices", [])] == [("ALLOW_ONCE", "once"), ("DENY_ONCE", "no")], "and every choice")
        for who in (bob, scout):
            self.ok((self.want("stranger", "questions for somebody else", "GET", path, who=who).data or []) == [], "are not listed")
        self.want("stranger", "somebody else's question", "GET", f"{path}/{call}", 404, "not_found", who=bob)
        answer(bob, call, status=404, code="not_found", case="stranger", name="somebody else answers")
        self.want("stranger", "a Silicon looks at the question about its call", "GET", f"{path}/{call}", 403, "carbon_required", who=scout)
        answer(scout, call, status=403, code="carbon_required", case="stranger", name="a Silicon answers for itself")
        # Ada's own sign-in is not enough: the answer has to come through the website.
        for name, headers in (("without the website", {}), ("with an empty signature", {"X-Connect-Timestamp": "", "X-Connect-Signature": ""}), ("with another secret", self.website(ada, secret="another")),
                              ("with the signature of another sign-in", self.website(ada, token=bob.token)), ("with an old signature", self.website(ada, age=3600)), ("with a signature from the future", self.website(ada, age=-3600))):
            answer(ada, call, status=403, code="website_required", case="stranger", name="an answer " + name, headers=headers)
        forged = {"method": "tools/call", "params": {"name": "trash_message", "arguments": {"to": "forged"}, "requestState": "guess", "inputResponses": {"approval_choice": {"action": "accept", "content": {"approval_choice": "ALLOW_ONCE"}}}}}
        refused = self.want("wrong", "a call that brings its own answer", "POST", f"{API}/connections/{desk}/mcp", 502, "invalid_params", who=scout, body=forged)
        self.ok(refused.json and refused.json["error"]["outcome_unknown"] is False and ran("forged") == [], "it is clear that nothing happened, and the service was not called")
        answer(ada, call, "ALLOW_EVERYTHING", 400, case="wrong", name="a choice that was not offered")
        self.ok(ran(to) == [], "still nothing happened")
        answer(ada, call, copy=1)
        self.ok(self.ended(scout, call, copy=0).get("status") == "completed" and ran(to) == ["ALLOW_ONCE"], "the call went on by itself and ran once", f"it ran {len(ran(to))} times")
        answer(ada, call, status=409, code="confirmation_closed", case="wrong", name="a second answer", copy=0)
        saved = self.tool(scout, desk, "trash_message", {"to": to}, name="the same key gives the result", **key).data or {}
        self.ok(saved.get("call_id") == call and ran(to) == ["ALLOW_ONCE"], "without another question or call")
        closed = self.want("works", "the question afterwards", "GET", f"{path}/{call}", who=ada).data or {}
        self.ok(closed.get("open") is False and closed["message"] == "" and closed["arguments"] is None and closed["answered_by"]["uuid"] == ada.uuid, "says who answered, and forgot the text")
        # Two answers at the same moment, a no, and a call that is cancelled.
        call = ask(scout, "race-" + self.tag)
        self.race("four answers to one confirmation", "POST", f"{path}/{call}", 409, who=ada, headers=self.website(ada), body={"choice": "ALLOW_ONCE"})
        self.ok(self.ended(scout, call).get("status") == "completed" and ran("race-" + self.tag) == ["ALLOW_ONCE"], "it ran once", f"it ran {len(ran('race-' + self.tag))} times")
        call = ask(scout, "no-" + self.tag, copy=1)
        answer(ada, call, "DENY_ONCE", name="say no", copy=0)
        error = self.ended(scout, call).get("error") or {}
        self.ok(error.get("code") == "confirmation_declined" and error.get("outcome_unknown") is False and ran("no-" + self.tag) == [], "nothing was sent")
        call = ask(scout, "stop-" + self.tag, copy=0)
        self.want("works", "cancel a waiting call on the other copy", "POST", f"{API}/calls/{call}/cancel", who=scout, copy=1)
        answer(ada, call, status=409, code="confirmation_closed", case="wrong", name="answer a cancelled call")
        self.ok(ran("stop-" + self.tag) == [], "nothing was sent")
        # What the service remembers is its own business: it asks no more.
        call = ask(scout, "always-" + self.tag, "send_message")
        answer(ada, call, "ALLOW_TOOL_ALWAYS", name="always allow")
        self.ok(self.ended(scout, call).get("status") == "completed", "it ran")
        self.tool(scout, desk, "send_message", {"to": "next-" + self.tag}, name="the next one runs at once")
        self.ok(ran("next-" + self.tag) == ["remembered"], "without a question")
        # Work: the admins answer, and the call goes on with the member's own sign-in, in whichever copy.
        amy, max_ = self.account("carbon", "amy.studio"), self.account("carbon", "max.studio")
        self.role(amy, "admin")
        self.role(max_, "member")
        work = self.connection(amy, "asking-work", "/mcp/asking", owner="organization:studio", visibility="organization:studio")["id"]
        call = ask(max_, "work-" + self.tag, connection=work, copy=0)
        self.want("stranger", "a member does not answer for the organization", "GET", f"{path}/{call}", 404, who=max_)
        self.want("stranger", "nor somebody outside", "GET", f"{path}/{call}", 404, who=ada)
        answer(amy, call, name="its admin does, on the other copy", copy=1)
        self.ok(self.ended(max_, call).get("status") == "completed" and ran("work-" + self.tag) == ["ALLOW_ONCE"], "it ran once", f"it ran {len(ran('work-' + self.tag))} times")
        # Where everybody uses their own account, its owner answers, and for a Silicon its custodian.
        pixel = self.account("silicon", "pixel.studio", max_)
        self.role(pixel, "member")
        own = self.connection(amy, "asking-own", "/mcp/asking", "per-user", owner="organization:studio", visibility="organization:studio")["id"]
        for who in (max_, pixel):
            to = f"own-{who.id}-{self.tag}"
            self.want("works", "connect their own account", "POST", f"{API}/connections/{own}/account", who=who, body={"kind": "bearer", "secret": "made-up-" + self.tag})
            call = ask(who, to, connection=own, copy=0)
            for copy in range(len(self.copies)):
                self.want("stranger", "an admin looks at a question about a member's own account", "GET", f"{path}/{call}", 404, "not_found", who=amy, copy=copy)
                listed = self.want("stranger", "an admin's open questions", "GET", path, who=amy, copy=copy).data or []
                self.ok(call not in [q["id"] for q in listed], "do not list it")
            answer(amy, call, status=404, code="not_found", case="stranger", name="an admin answers for a member's own account")
            self.ok(ran(to) == [], "nothing happened yet")
            question = self.want("works", "the owner of the account looks at it", "GET", f"{path}/{call}", who=max_).data or {}
            self.ok(question.get("arguments") == {"to": to} and (question.get("account") or {}).get("uuid") == who.uuid, "it shows what the call sends, and whose account it uses")
            answer(max_, call, name="the owner of the account answers, on the other copy", copy=1)
            self.ok(self.ended(who, call).get("status") == "completed" and ran(to) == ["ALLOW_ONCE"], "it ran once", f"it ran {len(ran(to))} times")
        # A question about work ends with the sign-in of whoever called. `later` looks at how it ended.
        brief = self.sign_in({"uuid": max_.uuid, "id": max_.id}, seconds=15)
        self.unanswered = (max_, amy, ask(brief, "late-" + self.tag, connection=work), lambda: ran("late-" + self.tag))

    def webhooks(self):
        ada, bob = self.ada, self.bob
        ping = self.event("ping", {})
        self.want("unsigned", "an event without a signature", "POST", "/webhooks/accounts", 401, "invalid_webhook_signature", body=ping)
        self.deliver(ping, secret="whsec_somebody_elses", case="wrong", status=401, code="invalid_webhook_signature", name="a wrong signature")
        self.deliver(ping, age=301, case="wrong", status=401, code="invalid_webhook_signature", name="a signature that is too old")
        self.deliver(ping, age=-301, case="wrong", status=401, code="invalid_webhook_signature", name="a signature from the future")
        self.deliver(b"{not json", case="wrong", status=400, code="invalid_webhook_body", name="signed, but not JSON")
        self.deliver(b"[]", case="wrong", status=400, code="invalid_webhook_body", name="signed, but no event")
        self.deliver(self.event("ping", {}, app="silicon-hook"), case="wrong", status=400, code="wrong_app", name="an event for another app")
        self.ok((self.deliver(ping, copy=0).json or {}) == {"received": True}, "it is received")
        self.ok((self.deliver(ping, copy=1, name="the same event on the other copy").json or {}).get("duplicate") is True, "it is known")
        again = self.event("ping", {})
        replies = together(4, lambda n: self.deliver(again, copy=n, name="one event four times at the same time"))
        self.ok(sum("duplicate" not in (r.json or {"duplicate": 1}) for r in replies) == 1, "one counts", f"{sum('duplicate' not in (r.json or {}) for r in replies)} counted")
        self.deliver(self.event("account.something_new", {"uuid": "x"}), name="an unknown kind of event is taken")
        # From here on Accounts itself sends the events, always to the last copy; the first one must know.
        self.standin("PUT", self.accounts + "/v1/apps/silicon-connect/webhook", {"url": self.copies[-1] + "/webhooks/accounts"}, basic="silicon-connect:" + self.app_secret)

        def change(who, action, body=None):
            answer = self.standin("POST", f"{self.accounts}/fixture/accounts/{who.uuid}/{action}", body or {})
            self.last = ("POST", "/webhooks/accounts")
            self.ok((answer["delivery"] or {}).get("status") == "delivered", f"Accounts delivers: {action}")
        mia = self.account("carbon", "mia")
        self.want("works", "Mia signs in", "GET", f"{API}/me", who=mia)
        change(mia, "id", {"id": f"c:mia2-{self.tag}"})
        change(mia, "rename", {"display_name": "Mia the Second"})
        me = self.want("works", "her new id and name", "GET", f"{API}/me", who=mia, copy=0).data or {}
        self.ok(me.get("id") == f"c:mia2-{self.tag}" and me.get("display_name") == "Mia the Second", "every copy knows them")
        # A new custodian.
        kit = self.account("silicon", "kit", ada)
        c = self.connection(kit, "kits")
        path = f"{API}/connections/{c['id']}"
        self.ok((self.want("works", "Ada looks after Kit", "GET", path, who=ada, copy=0).data or {}).get("access") == "custodian", "as its custodian")
        self.want("stranger", "Bob does not", "GET", path, 404, who=bob, copy=0)
        change(kit, "transfer", {"to": bob.uuid})
        self.want("stranger", "Ada loses it at once", "GET", path, 404, who=ada, copy=0)
        self.want("works", "Bob has it at once", "GET", path, who=bob, copy=0)
        # Signed out everywhere, while a call waits on the first copy.
        nils = self.account("carbon", "nils")
        c = self.connection(nils, "nils")
        time.sleep(1.1)  # times are whole seconds; a token of the same second stays valid
        waiting = self.pool.submit(self.send, "POST", f"{API}/connections/{c['id']}/mcp", who=nils, copy=0, body={"method": "tools/call", "params": {"name": "slow", "arguments": {"seconds": 10}}})
        until(lambda: any(call["status"] == "running" for call in self.send("GET", f"{API}/calls", who=nils).data or []))
        started = time.monotonic()
        self.deliver(self.event("membership.signed_out", {"uuid": nils.uuid, "membership_id": "silicon-connect:" + nils.uuid, "reason": "signed_out_everywhere"}), copy=1, name="Nils signs out everywhere")
        for copy in range(len(self.copies)):
            self.want("wrong", "his old token", "GET", f"{API}/me", 401, "signed_out", who=nils, copy=copy)
        answer = waiting.result()
        self.last = ("POST", f"{API}/connections/{c['id']}/mcp")
        self.ok(answer.status not in (0, 200, 500) and time.monotonic() - started < 6, "his waiting call ends", f"{answer.status} {answer.code} after {time.monotonic() - started:.0f} s")
        # Removed the app, and came back.
        nils = self.sign_in({"uuid": nils.uuid, "id": nils.id})
        path = f"{API}/connections/{c['id']}"
        self.share(nils, c["id"], bob.id, name="Nils shares with Bob")
        self.want("works", "Bob sees it", "GET", path, who=bob, copy=0)
        change(nils, "remove-app")
        self.want("stranger", "Nils removed Connect: his things close", "GET", path, 404, who=bob, copy=0)
        self.want("wrong", "and his token ends", "GET", f"{API}/me", 401, who=nils, copy=0)
        nils = self.sign_in({"uuid": nils.uuid, "id": nils.id})
        self.want("works", "he signs in again", "GET", path, who=nils)
        self.want("works", "and Bob sees it again", "GET", path, who=bob, copy=0)
        # Deleted.
        change(nils, "delete")
        self.want("stranger", "a deleted account's things are gone", "GET", path, 404, who=bob, copy=0)
        self.want("wrong", "and its token", "GET", f"{API}/me", 401, "account_deleted", who=nils, copy=0)

    def limits(self):
        """An account may look up 30 ids in a minute, on all copies together."""
        who = self.account("carbon", "nosy")
        codes = [self.send("GET", f"{API}/people/resolve?q=c:nobody-{n}", who=who).code for n in range(31)]
        self.last = ("GET", f"{API}/people/resolve")
        self.ok(codes == ["unknown_account"] * 30 + ["too_many_lookups"], "30 lookups in a minute, not more", f"{codes.count('unknown_account')} were answered")
        self.want("works", "others go on", "GET", f"{API}/people/resolve?q={self.scout.id}", who=self.ada)
        # A body that is too large. The server may stop reading before all of it was sent.
        address = urlparse(self.copies[0])
        connection = http.client.HTTPConnection(address.hostname, address.port, timeout=30)
        status = 0
        try:
            connection.putrequest("POST", f"{API}/reports")
            for name, value in (("Authorization", "Bearer " + self.ada.token), ("Content-Type", "application/json"), ("Content-Length", str(21 << 20))):
                connection.putheader(name, value)
            connection.endheaders()
            try:
                for _ in range(21):
                    connection.send(b" " * (1 << 20))
            except OSError:
                pass
            status = connection.getresponse().status
        except (OSError, http.client.HTTPException):
            status = "a closed connection"
        finally:
            connection.close()
        self.last = ("POST", f"{API}/reports")
        self.ok(status in (413, "a closed connection"), "a body of 21 MB is refused", f"got {status}")
        self.want(None, "the server goes on", "GET", f"{API}/me", who=self.ada, copy=0)

    # -- Every route once more, from a table -------------------------------------------------------------------

    def table(self):
        """A valid body for every route that takes one, and the fields it cannot go without."""
        c = "/connections/{connection}"
        text = "made-up"
        bodies = {
            ("POST", "/service-requests"): ({"service": text, "name": text, "note": text}, []),
            ("POST", "/services/{service}/connect"): ({"another": False, "owner": text, "url": text, "client_id": text, "client_secret": text}, []),
            ("PUT", "/admin/apps"): ({"issuer": "https://a.example", "client_id": text, "client_secret": text}, ["issuer", "client_id"]),
            ("PUT", "/admin/services/{service}"): ({k: v for k, v in self.definition.items()}, ["slug", "name", "auth"]),
            ("POST", "/admin/services/{service}/answer"): ({"add": True, "note": text}, ["add"]),
            ("POST", "/requests"): ({"connection": self.private["id"], "tools": ["echo"], "reason": text}, ["reason"]),
            ("POST", "/requests/{request}/decision"): ({"decisions": {"write": True}, "note": text}, ["decisions"]),
            ("POST", "/confirmations/{call}"): ({"choice": text}, ["choice"]),
            ("PUT", "/contacts/connection"): ({"enabled": True}, ["enabled"]),
            ("POST", "/contacts"): ({"id": self.bob.id, "name": text, "trust": 1}, ["id", "name", "trust"]),
            ("POST", "/reports"): ({"message": text, "pr": text}, ["message"]),
            ("POST", "/allow"): ({"account": self.bob.id, "silicon": self.scout.id}, ["account"]),
            ("POST", "/directory"): ({"name": text, "description": text, "category": text, "source_url": text, "template": {}}, ["name"]),
            ("PUT", "/directory/{entry}"): ({"input": {"name": text}, "version": 1}, ["input", "version"]),
            ("POST", "/directory/{entry}/release"): ({"message": text}, []),
            ("POST", "/directory/{entry}/review"): ({"approve": True, "version": 1, "note": text}, ["approve", "version"]),
            ("POST", "/directory/{entry}/access"): ({"account": self.bob.id}, ["account"]),
            ("POST", "/connections"): ({"name": text, "transport": "http", "url": text, "args": [], "auth_mode": "none", "visibility": "invited"}, ["name", "transport", "auth_mode"]),
            ("PATCH", c): ({"name": text, "description": text, "visibility": "invited", "version": 1}, []),
            ("POST", c + "/access"): ({"account": self.bob.id, "role": "use", "tools": ["echo"]}, ["account"]),
            ("PUT", c + "/policies"): ({"tool": "echo", "account": self.bob.id, "enabled": False}, ["tool", "enabled"]),
            ("POST", c + "/account"): ({"kind": "bearer", "secret": text, "label": text}, ["kind", "secret"]),
            ("POST", c + "/account/authorize"): ({"client_id": text, "client_secret": text, "default_app": False}, []),
            ("POST", c + "/mcp"): ({"method": "tools/list", "timeout_ms": 1000, "idempotency_key": text}, ["method"]),
            ("POST", "/hosts"): ({"name": text}, ["name"]),
            ("POST", "/hosts/{host}/poll"): ({"registered_connections": [], "capabilities": {}}, []),
            ("POST", "/hosts/{host}/jobs/{job}/result"): ({"error": {"code": text, "message": text}}, []),
            ("POST", "/hosts/{host}/jobs/{job}/progress"): ({"progress": 1}, ["progress"]),
        }
        return {(method, API + path): value for (method, path), value in bodies.items()}

    def sweeps(self):
        ada, bob = self.ada, self.bob
        bodies = self.table()
        # Everything here belongs to Ada, and Bob was never let in.
        ids = {"connection": self.private["id"], "account": self.scout.uuid, "call": self.call, "index": str(self.asset), "host": self.host, "job": self.job["id"] if hasattr(self, "job") else "missing",
               "entry": self.entry, "request": self.request, "service": self.mail, "org": "studio", "id": self.photo, "ticket": "mpd_made_up"}

        def fill(route, **change):
            return re.sub(r"\{\*?(\w+)\}", lambda m: change.get(m[1], ids.get(m[1], "missing")), route)
        api = sorted((method, route) for method, route in self.routes if route.startswith(API))
        machine = {route for _, route in api if route.startswith(API + "/hosts/{host}/")}
        for method, route in api:
            body = bodies[method, route][0] if (method, route) in bodies else NOTHING
            if method not in ("GET", "DELETE") and body is NOTHING and not re.search(r"/(ticket|cancel|subscription)$", route):
                self.note(False, "this route needs a line in table()", method, route, "add its body")
            code = "host_authentication_required" if route in machine else "authentication_required"
            if route not in OPEN:
                self.want("unsigned", "without a sign-in", method, fill(route), 401, code, body=body)
                self.want("unsigned", "with a made-up token", method, fill(route), 401, body=body, who="made.up.token")
            query = f"?silicon={self.scout.id}" if "/allow/" in route else f"?from={ada.id}" if route.endswith("/status") else ""
            mine = "{" in route and route not in OPEN and "/admin/" not in route and not route.startswith((API + "/services/", API + "/service-requests/"))
            if mine or query:
                self.want("stranger", "with somebody else's sign-in", method, fill(route) + query, 401 if route in machine else (403, 404), body=body, who=bob)
        for name, path in (("connection", f"{API}/connections/{self.private['id']}"), ("machine", f"{API}/hosts/{self.host}"), ("entry", f"{API}/directory/{self.entry}"), ("question", f"{API}/requests/{self.request}"), ("call", f"{API}/calls/{self.call}")):
            self.want(None, f"after all this Ada still has her {name}", "GET", path, who=ada)
        # Ids that do not exist or are nonsense, one parameter at a time.
        for method, route in api:
            names = re.findall(r"\{(\w+)\}", route)
            body = bodies[method, route][0] if (method, route) in bodies else NOTHING
            who = self.host_token if route in machine else self.admin if "/admin" in route or route.endswith("/review") else ada
            for name in names:
                allowed = (200, 400, 404, 422) if route == API + "/service-requests/{service}" else (400, 401, 404, 422) if name == "host" and route in machine else (400, 403, 404, 409, 422) if route.endswith("/{service}/connect") else (400, 404, 422)
                values = [("an unknown id", "nope"), ("an id with a zero byte", "a%00b"), ("an id that is no text", "%ff%fe"), ("a very long id", "x" * 3000), ("an emoji", quote("🦊")), ("a path", "..%2F..%2Fetc")]
                if route == API + "/admin/services/{service}":
                    values = values[1:]  # an unknown one is added
                for label, value in values:
                    self.want("wrong", f"{{{name}}}: {label}", method, fill(route, **{name: value}), allowed, body=body, who=who)
        # Bodies that are not JSON, miss a field, or have the wrong type.
        for (method, route), (body, needed) in sorted(bodies.items()):
            if (method, route) not in self.routes:
                self.note(False, "table() has a route that main.rs does not", method, route, "remove its line")
                continue
            who = self.host_token if route in machine else self.admin if "/admin" in route or route.endswith("/review") else ada
            path = fill(route)
            for label, raw in (("no JSON", b"{oops"), ("nothing", b""), ("a list", b'[{"no": 1}]'), ("a text", b'"x"'), ("broken text", b'{"\xff":1}')):
                self.want("wrong", "a body with " + label, method, path, JSON_ERRORS, raw=raw, who=who)
            self.want("wrong", "a body that is not called JSON", method, path, JSON_ERRORS, raw=json.dumps(body).encode(), headers={"Content-Type": "text/plain"}, who=who)
            for field in needed:
                self.want("wrong", f"without {field}", method, path, JSON_ERRORS, body={k: v for k, v in body.items() if k != field}, who=who)
            for field, value in body.items():
                if field in ("progress",):
                    continue  # any JSON is progress
                self.want("wrong", f"{field} of the wrong type", method, path, JSON_ERRORS, body={**body, field: {"no": 1} if not isinstance(value, dict) else "no"}, who=who)
        # Text that PostgreSQL cannot store in a column.
        for name, method, path, body in (("a connection's name", "POST", f"{API}/connections", {"name": "a\0b", "transport": "http", "url": self.services + "/mcp/public", "auth_mode": "none"}),
                                         ("a directory entry's name", "POST", f"{API}/directory", {"name": "a\0b"}), ("a machine's name", "POST", f"{API}/hosts", {"name": "a\0b"}),
                                         ("an account", "POST", f"{API}/connections/{self.private['id']}/access", {"account": "a\0b"}), ("a question's connection", "POST", f"{API}/requests", {"connection": "a\0b", "tools": ["x"], "reason": "a"}),
                                         ("a wish", "POST", f"{API}/service-requests", {"service": "a\0b"}), ("a wish's name", "POST", f"{API}/service-requests", {"name": "a\0b"})):
            self.want("wrong", "a zero byte in " + name, method, path, (400, 404, 422), body=body, who=ada)
        kept = self.want("works", "a zero byte in a call's words", "POST", f"{API}/connections/{self.private['id']}/mcp", who=ada, body={"method": "tools/call", "params": {"name": "echo", "arguments": {"message": "a\0b 🦊"}}, "idempotency_key": "a\0b"}).data or {}
        self.ok(((kept.get("result") or {}).get("structuredContent") or {}).get("arguments") == {"message": "a\0b 🦊"}, "arrives as it was")

    def later(self):
        """What takes time: links and waits that end by themselves, and Tings that arrive once."""
        link, made = self.old_link
        time.sleep(max(0, 62 - (time.monotonic() - made)))
        self.want("wrong", "a download link after a minute", "GET", link, 404, "download_expired")
        pollers, _ = self.quiet
        self.last = ("POST", f"{API}/hosts/{self.host}/poll")
        self.ok(all(p.result().status == 200 for p in pollers), "a machine's wait without work ends by itself")
        self.want("works", "remove the machine", "DELETE", f"{API}/hosts/{self.host}", who=self.ada)
        self.want("wrong", "its token ends with it", "POST", f"{API}/hosts/{self.host}/poll", 401, "host_authentication_required", who=self.host_token, body={})
        self.want("works", "delete the connection", "DELETE", f"{API}/connections/{self.private['id']}", who=self.ada)
        self.want("works", "delete the entry", "DELETE", f"{API}/directory/{self.entry}", who=self.ada)
        shown = self.want("works", "a result goes with its connection", "GET", f"{API}/calls/{self.call}", who=self.ada).data or {}
        self.ok(shown.get("result_expired") is True and shown.get("result") is None, "the call stays")
        member, admin, call, ran = self.unanswered
        error = self.ended(member, call).get("error") or {}
        self.ok(error.get("code") == "confirmation_expired" and error.get("outcome_unknown") is False and ran() == [], "a question that nobody answered in time ends the call, and nothing was sent")
        self.want("wrong", "an answer that is too late", "POST", f"{API}/confirmations/{call}", 409, "confirmation_closed", who=admin, headers=self.website(admin), body={"choice": "ALLOW_ONCE"})
        expected = {("connectionShared", self.bob.uuid), ("directoryEntryShared", self.bob.uuid), ("serviceAnswered", self.bob.uuid), ("permissionRequested", self.ada.uuid), ("bugReported", self.admin.uuid), ("permissionDecided", self.rex.uuid), ("releaseReviewed", self.ada.uuid),
                    ("confirmationRequested", admin.uuid), ("confirmationAnswered", member.uuid), ("confirmationAnswered", self.scout.uuid)}

        def arrived():
            tings = self.standin("GET", self.near + "/fixture/tings")
            return tings if expected <= {(t["type"].partition(".")[2], t["for"]) for t in tings} else None
        self.last = ("", "")
        # Entries that were deleted meanwhile lose their Tings, so only what must arrive is asked for.
        expected -= {("directoryEntryShared", self.bob.uuid), ("releaseReviewed", self.ada.uuid)}
        until(arrived, 20, 0.5)
        tings = self.standin("GET", self.near + "/fixture/tings")
        kinds = {(t["type"].partition(".")[2], t["for"]) for t in tings}
        self.ok(expected <= kinds, "Tings arrive", "missing: " + ", ".join(sorted(kind for kind, _ in expected - kinds)))
        keys = collections.Counter(t["key"] for t in tings)
        self.ok(keys and max(keys.values()) == 1, "each Ting arrives once", f"{sum(n > 1 for n in keys.values())} arrived more than once")
        self.ok(not any(secret in json.dumps(tings) for secret in self.never), "no Ting has a secret in it")

    def coverage(self):
        """Compare what was called with what main.rs offers."""
        self.area = "coverage"
        for method, route in sorted(self.routes):
            excused = MISSING_CASES.get(route, {})
            for case in CASES:
                if case not in self.cases[method, route] and case not in excused and f"{case} {method}" not in excused:
                    self.note(False, f"no check for the case '{case}'", method, route, "add one, or say in MISSING_CASES why there is none")
        called = [pair for pair in self.routes if self.cases[pair]]
        print("\nRoutes and the cases that were checked:")
        for method, route in sorted(self.routes, key=lambda pair: (pair[1], pair[0])):
            print(f"  {method:6} {route:62} {' '.join(case for case in CASES if case in self.cases[method, route])}")
        return len(called)

    def run(self):
        areas = (self.open_pages, self.signing_in, self.connections, self.access, self.provider_accounts, self.calls, self.erased_results, self.hosts, self.sign_in_at_a_service, self.service_catalog, self.requests,
                 self.directory, self.people, self.tings, self.reports, self.organizations, self.confirmations, self.webhooks, self.limits, self.sweeps, self.later)
        for area in areas:
            self.area = area.__name__.replace("_", " ")
            before, failed, started, self.slowest = self.passed, len(self.failed), time.monotonic(), (0, "", "")
            try:
                area()
            except Exception as error:  # One broken area must not hide the others. Its text could be private, its place is not.
                line = next((frame for frame in reversed(traceback_lines(error))), "?")
                self.note(False, "this area could not finish", detail=f"{type(error).__name__} at line {line}")
            print(f"{self.area}: {self.passed - before} good, {len(self.failed) - failed} failed, {time.monotonic() - started:.0f} s (slowest {self.slowest[0]:.1f} s, {self.slowest[1]} {self.slowest[2]})", flush=True)
        called = self.coverage()
        print(f"\n{called} of {len(self.routes)} routes and methods called on {len(self.copies)} cop{'ies' if self.two else 'y'}. {self.passed} checks good, {len(self.failed)} failed.")
        if self.two:
            print(f"{len(self.across)} of them needed both copies.")
        for name in sorted(set(self.skipped)):
            print("NOT PROVEN with one copy: that copies share this: " + name)
        return 1 if self.failed else 2 if self.skipped else 0


def traceback_lines(error):
    trace, lines = error.__traceback__, []
    while trace:
        if trace.tb_frame.f_code.co_filename == __file__:
            lines.append(trace.tb_lineno)
        trace = trace.tb_next
    return lines


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--copy", action="append", required=True, help="a running copy of the server; give it twice for two")
    parser.add_argument("--neighbours", default="http://127.0.0.1:4255", help="tests/pods/neighbours.py; it knows where the other stand-ins are")
    parser.add_argument("--routes", type=Path, default=ROOT / "crates/server/src/main.rs")
    args = parser.parse_args()
    routes = routes_of(args.routes.read_text())
    sys.exit(Test([copy.rstrip("/") for copy in args.copy], args.neighbours.rstrip("/"), routes).run())


if __name__ == "__main__":
    main()
