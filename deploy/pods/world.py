#!/usr/bin/env python3
"""The made-up neighbours of the copies, all in one container: Accounts (port 9001), MCP servers (9002), and Ting,
Organizations and Contacts (9003).

It runs the fakes of tests/e2e and adds what they lack: proofs for Ting, a Ting that counts what arrives, and calls of
more than ten seconds. Everything here is made up.
"""
import collections
import functools
import sys
import threading
import time
from http.server import ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tests/e2e"))
import accounts_fake  # noqa: E402
import fixtures  # noqa: E402

ACCOUNTS, MCP, TING = (f"http://127.0.0.1:{port}" for port in (9001, 9002, 9003))
WEBHOOK_SECRET = "whsec_made_up_for_two_copies"


class Accounts(accounts_fake.Handler):
    def route(self, method, path, parts, body):
        if method == "POST" and parts[:2] == ["v1", "proofs"]:
            self.require_app()
            return 200, {"proof_id": "made-up", "proof_token": "sap_made_up"}
        return super().route(method, path, parts, body)


class Ting(accounts_fake.Handler):
    arrived = collections.Counter()

    def route(self, method, path, parts, body):
        if parts[:2] == ["v1", "integrations"]:  # Organizations: nobody is in one
            claims = self.fake.introspect({"token": self.headers.get("Authorization", "").removeprefix("Bearer ")})
            return 200, {"account_uuid": claims.get("sub"), "organizations": [], "groups": [], "share_targets": []}
        if path == "/v1/tings":
            time.sleep(0.2)  # enough for a second copy to send the same one
            self.arrived[body["key"]] += 1
        return 200, {"id": "made-up", "items": [], "total": 0, "arrived": self.arrived} if method == "GET" else {"id": "made-up", "items": []}


def longer(answer):
    """The slow tool of tests/e2e waits ten seconds at most. Wait the rest here."""
    def wait(message, *rest):
        seconds = (message.get("params") or {}).get("arguments", {}).get("seconds", 0)
        time.sleep(max(0, seconds - 10))
        return answer(message, *rest)
    return wait


def tools(original):
    listed = original()
    next(t for t in listed if t["name"] == "slow")["inputSchema"]["properties"]["seconds"]["maximum"] = 60
    return listed


def main():
    ThreadingHTTPServer.request_queue_size = 256
    accounts_fake.Fake.claims_of = functools.lru_cache(4096)(accounts_fake.Fake.claims_of)  # its signatures are slow
    fixtures.mcp_result = longer(fixtures.mcp_result)
    fixtures.tools = functools.partial(tools, fixtures.tools)
    servers = [ThreadingHTTPServer(("127.0.0.1", port), handler)
               for port, handler in ((9001, Accounts), (9002, fixtures.Handler), (9003, Ting))]
    servers[0].fake = accounts_fake.Fake(ACCOUNTS, accounts_fake.DEFAULT_SECRET)
    servers[0].fake.webhook = {"url": "http://127.0.0.1:8080/webhooks/accounts", "secret": WEBHOOK_SECRET}
    servers[1].fixture = fixtures.Fixtures(MCP)
    servers[2].fake = servers[0].fake
    for server in servers[1:]:
        threading.Thread(target=server.serve_forever, daemon=True).start()
    servers[0].serve_forever()


if __name__ == "__main__":
    main()
