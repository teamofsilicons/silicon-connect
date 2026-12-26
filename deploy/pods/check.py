#!/usr/bin/env python3
"""The steps of two-copies.sh and measure.sh that talk to the copies. It runs beside them, in the container of world.py:

    check.py old | moved | shared | live | once | stopping | again | load SECONDS

Copy 1 answers on port 8080 and copy 2 on 8081. A step prints what went wrong and ends with an error, or prints nothing.
"""
import concurrent.futures
import html
from http.cookiejar import CookieJar
import json
import re
import sys
import threading
import time
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import HTTPCookieProcessor, HTTPRedirectHandler, ProxyHandler, Request, build_opener

from world import ACCOUNTS, MCP, TING

COPY = {1: "http://127.0.0.1:8080", 2: "http://127.0.0.1:8081"}
STATE = Path("/tmp/state.json")  # what one step leaves for the next
OPENER = build_opener(ProxyHandler({}))


def http(url, body=None, token=None, method=None, timeout=90):
    """Status and answer. Only a connection that breaks is an exception."""
    headers = {"Content-Type": "application/json"} | ({"Authorization": f"Bearer {token}"} if token else {})
    data = None if body is None else json.dumps(body).encode()
    try:
        with OPENER.open(Request(url, data, headers, method=method), timeout=timeout) as answer:
            status, raw = answer.status, answer.read()
    except HTTPError as error:
        status, raw = error.code, error.read()
    try:
        return status, json.loads(raw)
    except ValueError:
        return status, raw


def api(copy, path, body=None, who="ada", method=None):
    """The data of a call that must work."""
    status, answer = http(f"{COPY[copy]}/api/v1{path}", body, state["tokens"].get(who, who), method)
    assert status == 200, f"{method or ('GET' if body is None else 'POST')} {path} on copy {copy}: {status} {str(answer)[:300]}"
    return answer["data"]


def call(copy, connection, tool, arguments, who="ada"):
    params = {"name": tool, "arguments": arguments}
    return api(copy, f"/connections/{connection}/mcp", {"method": "tools/call", "params": params}, who)


def person(kind, handle, custodian=None):
    made = http(f"{ACCOUNTS}/fixture/accounts", {"kind": kind, "handle": handle, "custodian": custodian})[1]
    state["tokens"][handle] = http(f"{ACCOUNTS}/fixture/token", {"uuid": made["uuid"]})[1]["access_token"]
    return made["uuid"]


def connection(copy, name, path, auth):
    return api(copy, "/connections", {"name": name, "transport": "http", "url": MCP + path, "auth_mode": auth})["id"]


def eventually(what, probe, seconds=20):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if found := probe():
            return found
        time.sleep(0.1)
    raise AssertionError(f"{what}: not within {seconds} seconds")


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *_):
        return None


def sign_in_at_provider(name, start, finish):
    """A browser that begins on one copy and comes back to another."""
    page = api(start, f"/connections/{name}/account/authorize", {})["authorization_url"]
    browser = build_opener(ProxyHandler({}), HTTPCookieProcessor(CookieJar()), NoRedirect())
    page = page.replace(COPY[1], COPY[start])
    provider = html.unescape(re.search(r"href=['\"]([^'\"]+)", browser.open(page).read().decode()).group(1))
    try:
        browser.open(provider)
        raise AssertionError("the provider did not send the browser back")
    except HTTPError as error:
        back = error.headers["Location"]
    assert browser.open(back.replace(COPY[1], COPY[finish])).status == 200


def picture(copy):
    """Everything somebody sees, in its order. Whether a host is online changes by itself."""
    connections = api(copy, "/connections")
    calls = api(copy, "/calls")
    return {
        "me": {k: v for k, v in api(copy, "/me").items() if k != "expires_at"},
        "connections": connections,
        "access": [api(copy, f"/connections/{c['id']}/access") for c in connections],
        "calls": [api(copy, f"/calls/{c['id']}") for c in calls],
        "hosts": [(h["id"], h["name"]) for h in api(copy, "/hosts")],
    }


# -- the steps --------------------------------------------------------------------------------------------------------

def old():
    """Somebody uses the server of today, with SQLite."""
    state.update(tokens={}, ids=[])
    ada = person("carbon", "ada")
    person("silicon", "bo", ada)
    connection(1, "docs", "/mcp/public", "none")
    connection(1, "mail", "/mcp/bearer", "shared")
    connection(1, "drive", "/mcp/oauth", "shared")
    gone = connection(1, "gone", "/mcp/public", "none")
    api(1, "/connections/mail/account", {"kind": "bearer", "secret": "fixture-owner-token", "label": "Ada 🦊"})
    sign_in_at_provider("drive", 1, 1)
    api(1, "/connections/mail/access", {"account": "si:bo", "tools": ["whoami"]})
    api(1, "/hosts", {"name": "desk"})
    for message in ("", "it's \"quoted\" 🦊", "x" * 6_000_000):
        call(1, "docs", "echo", {"message": message})
    call(1, "mail", "whoami", {}, "bo")
    api(1, f"/connections/{gone}", method="DELETE")
    state["picture"] = picture(1)
    state["ids"] = [gone] + [c["id"] for kind in ("connections", "calls") for c in state["picture"][kind]]


def moved():
    """The same after the move, and the saved sign-ins still work."""
    for copy in COPY:
        same(picture(copy), copy)
        assert call(copy, "mail", "whoami", {}, "bo")["result"]["structuredContent"]["account"] == "provider-owner"
        assert call(copy, "drive", "whoami", {})["result"]["structuredContent"]["account"] == "oauth-owner"
    new = connection(1, "new", "/mcp/public", "none")
    assert new not in state["ids"], "an id was given out twice"


def same(now, copy):
    for part, before in state["picture"].items():
        assert now[part] == before, f"{part} on copy {copy} is not what it was"


def shared():
    """1: what copy 1 saves, copy 2 reads at once. Sign-ins too."""
    made = connection(1, "one", "/mcp/oauth", "shared")
    assert made in [c["id"] for c in api(2, "/connections")]
    sign_in_at_provider("one", 1, 2)
    for copy in COPY:
        assert call(copy, "one", "whoami", {})["result"]["structuredContent"]["account"] == "oauth-owner"
    picture_call = call(1, "docs", "nested", {"options": {}})["call_id"]
    ticket = api(1, f"/calls/{picture_call}/assets/0/ticket", {})["url"].replace(COPY[1], COPY[2])
    assert [http(ticket)[0], http(ticket)[0]] == [200, 404], "a download link of copy 1 must work once on copy 2"
    key = {"method": "tools/call", "params": {"name": "write", "arguments": {"value": "1"}}, "idempotency_key": "made-up"}
    assert len({api(copy, "/connections/docs/mcp", key)["call_id"] for copy in (1, 2, 1)}) == 1, "a call ran twice"
    # Signed out at Accounts, which tells copy 1.
    eve = person("carbon", "eve")
    api(2, "/connections", who="eve")
    http(f"{ACCOUNTS}/fixture/accounts/{eve}/remove-app", {})
    assert http(f"{COPY[2]}/api/v1/connections", token=state["tokens"]["eve"])[0] == 401, "copy 2 still accepts a sign-in that ended"


def live():
    """2: a host waits on copy 1 for a job made on copy 2. A cancel on copy 2 ends a call on copy 1."""
    made = api(1, "/hosts", {"name": "laptop"})
    host, token = made["host"]["id"], made["host_token"]
    local = api(1, "/connections", {"name": "local", "transport": "stdio", "host_id": host, "command": "/bin/true",
                                    "args": [], "auth_mode": "none"})["id"]
    arrived, stop = [], threading.Event()

    def wait_for_jobs():
        while not stop.is_set():
            found = api(1, f"/hosts/{host}/poll", {"registered_connections": [local], "capabilities": {}}, token)
            for job in found["jobs"]:
                arrived.append(time.monotonic())
                listed = {"tools": [{"name": "hello", "inputSchema": {"type": "object"}}]}
                api(1, f"/hosts/{host}/jobs/{job['id']}/result", {"result": listed, "error": None}, token)

    with concurrent.futures.ThreadPoolExecutor() as pool:
        waiting = pool.submit(wait_for_jobs)
        try:
            time.sleep(3)
            for _ in range(3):
                begin, before = time.monotonic(), len(arrived)
                answer = api(2, f"/connections/{local}/mcp", {"method": "tools/list", "params": {}})
                assert answer["result"]["tools"][0]["name"] == "hello"
                assert len(arrived) > before and arrived[-1] - begin < 3, "the job came late"
                assert time.monotonic() - begin < 5, "the answer came late"
        finally:
            stop.set()
            slow = pool.submit(http, f"{COPY[1]}/api/v1/connections/docs/mcp",
                               {"method": "tools/call", "params": {"name": "slow", "arguments": {"seconds": 30}}}, state["tokens"]["ada"])
        running = eventually("the slow call runs", lambda: next(
            (c["id"] for c in api(2, "/calls") if c["status"] == "running" and c.get("tool_name") == "slow"), None))
        begin = time.monotonic()
        api(2, f"/calls/{running}/cancel", {})
        assert slow.result(timeout=20)[0] != 200, "the cancelled call answered as if nothing happened"
        assert time.monotonic() - begin < 5, "the call on copy 1 did not end"
        assert [api(copy, f"/calls/{running}")["status"] for copy in COPY] == ["cancelled"] * 2
        waiting.result(timeout=30)


def once():
    """3: both copies send waiting Tings on a timer. Each must arrive exactly once."""
    people = [person("carbon", f"friend-{n}") for n in range(20)]
    for n, uuid in enumerate(people):
        api(1 + n % 2, "/connections/docs/access", {"account": uuid})
    count = lambda: http(TING)[1]["arrived"]  # noqa: E731
    eventually("every Ting arrives", lambda: len(count()) >= state.get("tings", 0) + len(people), 60)
    time.sleep(7)
    assert set(count().values()) == {1}, f"{sum(n > 1 for n in count().values())} of {len(count())} Tings arrived more than once"
    state["tings"] = len(count())


def stopping():
    """4: copy 1 gets SIGTERM while it answers. A load balancer asks /readyz every half second."""
    ready, codes, done = {1: True, 2: True}, set(), threading.Event()

    def balancer():
        while not done.wait(0.5):
            try:
                code = http(COPY[1] + "/readyz", timeout=5)[0]
            except OSError:
                code = 0
            codes.add(code)
            ready[1] = code == 200

    def visitor(number):
        failed = asked = 0
        while not done.is_set():
            copy = 1 if ready[1] and number % 2 else 2
            try:
                failed += http(f"{COPY[copy]}/api/v1/connections", token=state["tokens"]["ada"])[0] != 200
            except OSError:
                failed += 1
            asked += 1
            time.sleep(0.05)
        return failed, asked

    with concurrent.futures.ThreadPoolExecutor() as pool:
        slow = pool.submit(call, 1, "docs", "slow", {"seconds": 20})
        pool.submit(balancer)
        visitors = [pool.submit(visitor, n) for n in range(8)]
        time.sleep(3)
        Path("/tmp/go").touch()  # two-copies.sh now sends the signal
        try:
            answer = slow.result(timeout=60)
            assert api(2, f"/calls/{answer['call_id']}")["status"] == "completed"
            time.sleep(2)
        finally:
            done.set()
        results = [visitor.result() for visitor in visitors]
        assert not sum(failed for failed, _ in results), f"{sum(f for f, _ in results)} of {sum(a for _, a in results)} requests failed"
        assert 503 in codes, "/readyz never said that copy 1 stops"
    state["picture"] = picture(2)


def again():
    """5: both copies started again with nothing kept."""
    for copy in COPY:
        same(picture(copy), copy)
        assert call(copy, "drive", "whoami", {})["result"]["structuredContent"]["account"] == "oauth-owner"


def load(seconds):
    """Requests a second, and how long the slowest 5 in 100 take, for the list of connections of one person."""
    state.update(tokens={})
    person("carbon", "ada")
    for n in range(10):
        connection(1, f"c{n}", "/mcp/public", "none")
    end, times = time.monotonic() + float(seconds), []

    def visitor():
        while (begin := time.monotonic()) < end:
            api(1, "/connections")
            times.append(time.monotonic() - begin)

    with concurrent.futures.ThreadPoolExecutor() as pool:
        for running in [pool.submit(visitor) for _ in range(8)]:
            running.result()
    times.sort()
    print(f"{len(times) / float(seconds):.0f} requests a second, the slowest 5 in 100 take {times[len(times) * 95 // 100] * 1000:.0f} ms or more")


state = json.loads(STATE.read_text()) if STATE.exists() else {}
if __name__ == "__main__":
    step = {f.__name__: f for f in (old, moved, shared, live, once, stopping, again, load)}[sys.argv[1]]
    try:
        step(*sys.argv[2:])
    except AssertionError as error:
        sys.exit(f"{step.__name__}: {error}")
    STATE.write_text(json.dumps(state))
