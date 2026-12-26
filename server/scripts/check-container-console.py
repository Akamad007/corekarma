"""Check the packaged console's credentials, sessions and database controls over HTTPS."""
import hashlib
import http.client
import json
import re
import secrets
import ssl
import sys
from contextlib import closing
from datetime import datetime, timedelta
from pathlib import Path
from uuid import UUID


TOKEN_LIST = "/console/client-tokens"
SESSIONS = "/console/browser-sessions"
VIEW = "X-Compute-Session-View"
DATABASE = "/console/admin/database"
ADMIN_LOGIN = "/console/admin/password-session"


def check(directory, port):
    if not __debug__:
        raise RuntimeError("Run the console checks with Python assertions enabled")
    tls = ssl.create_default_context(cafile=directory / "ca.pem")
    origin = f"https://localhost:{port}"
    headers = {"X-Compute-Console": "1", "Origin": origin}
    with closing(http.client.HTTPSConnection("localhost", port, context=tls, timeout=8)) as client:
        def request(path, body=None, status=200, *, auth=None):
            method = "GET" if body is None else "POST"
            client.request(method, path, headers={**(headers if auth is None else auth), "Content-Type": "application/json"},
                           body=None if body is None else json.dumps(body))
            response = client.getresponse()
            payload = response.read()
            # The server can reject a request before consuming its body.
            # Start the next check on a fresh connection, never replay a POST.
            if response.status >= 400 and body is not None:
                client.close()
            assert response.status == status, f"{method} {path}: expected {status}, got {response.status}"
            if path == "/admin":
                assert response.headers.get_content_type() == "text/html"
                return response, payload.decode("utf-8")
            return response, json.loads(payload) if payload else None

        login = {"username": "image-check", "password": (directory / "admin-password").read_text().strip()}
        response, _ = request("/console/password-session", login, 204)
        headers["Cookie"] = response.getheader("Set-Cookie").split(";", 1)[0]
        _, overview = request("/console/overview")
        assert overview["scope"] == "admin" and overview["admin_database"] is False
        headers[VIEW] = overview["session_view"]

        invites = "/console/admin/invitations"
        account = {"username": "image-invitation-check"}
        _, first = request(invites, account)
        _, second = request(invites, account)
        assert first["id"] == second["id"] and first["code"] != second["code"]
        assert re.fullmatch(r"[a-f0-9]{64}", second["code"])
        for state in ("pending", "revoked"):
            _, history = request(invites)
            row, = [item for item in history if item["id"] == second["id"]]
            assert row["state"] == state and row["expires"] and row["username"] == account["username"]
            assert "code" not in row
            if state == "pending":
                _, revoked = request(f"{invites}/{second['id']}/revoke", {})
                assert revoked == {"changed": True}
        print("PASS authenticated admin invitation issue, replacement, revocation, and history")
        check_client_access(request, origin)
        check_account_containment(request, origin, overview["account"], headers)
        check_browser_sessions(request, headers, login, overview["account"])


def invite_customer(request, origin, *, check_replay=True):
    """Use a fresh synthetic account in each disposable installation and restore."""
    browser = {"X-Compute-Console": "1", "Origin": origin}
    name = "customer-" + secrets.token_hex(6)
    _, invite = request("/console/admin/invitations", {"username": name})
    login = {"username": name, "password": secrets.token_urlsafe(30)}
    acceptance = {**login, "invitation": invite["code"]}
    response, _ = request("/console/invitation/accept", acceptance, 204, auth=browser)
    cookie = response.getheader("Set-Cookie")
    assert all(flag in cookie for flag in ("Secure", "HttpOnly", "SameSite=Strict"))
    if check_replay:
        request("/console/invitation/accept", acceptance, 403, auth=browser)
    browser, account = customer_session(request, origin, cookie)
    return browser, account, login


def customer_session(request, origin, cookie):
    browser = {"X-Compute-Console": "1", "Origin": origin, "Cookie": cookie.split(";", 1)[0]}
    _, overview = request("/console/overview", auth=browser)
    assert overview["scope"] == "consumer"
    browser[VIEW] = overview["session_view"]
    return browser, overview["account"]


def check_client_access(request, origin):
    browser, account, _ = invite_customer(request, origin)
    request("/console/admin?kind=accounts", status=403, auth=browser)
    _, read = request("/console/client-token?access=read_only", {}, auth=browser)
    _, work = request("/console/client-token", {}, auth=browser)
    monitor = {"Authorization": "Bearer " + read["token"]}
    submit = {"Authorization": "Bearer " + work["token"]}
    for credential, scope in ((monitor, "consumer_read"), (submit, "consumer")):
        _, identity = request("/v1/me", auth=credential)
        assert identity["tenant"] == account and identity["scope"] == scope
    request("/console/session", {}, 401, auth={**monitor, "Origin": origin, "X-Compute-Console": "1"})
    request("/metrics", status=403, auth=submit)
    request("/v1/me", status=401, auth={})
    check_token_revocation(request, browser, account, read, work)
    customer = "/console/admin/accounts/" + account
    request(customer + "/access", {"disabled": True})
    request("/console/overview", status=401, auth=browser)
    request("/v1/me", status=403, auth=monitor)
    request(customer + "/manage", {"action": "revoke_consumer_tokens"})
    request(customer + "/access", {"disabled": False})
    request("/console/overview", status=401, auth=browser)
    for auth in (monitor, submit):
        request("/v1/me", status=403, auth=auth)
    print("PASS customer invitation, protected cookie, role boundaries, token scopes, suspension and revocation")


def check_token_revocation(send, browser, account, read, work):
    origin = browser["Origin"]
    submit = {"Authorization": "Bearer " + work["token"]}
    monitor = {"Authorization": "Bearer " + read["token"]}
    assert read["id"] != work["id"]
    assert (read["scope"], work["scope"]) == ("consumer_read", "consumer")
    sensitive = set()
    for credential in (read, work):
        assert str(UUID(credential["id"])) == credential["id"]
        secret = credential["token"]
        sensitive.update((secret.lower(), hashlib.sha256(secret.encode()).hexdigest()))
    revoke = f"{TOKEN_LIST}/{work['id']}/revoke"

    def request(*args, **kwargs):
        response, result = send(*args, **kwargs)
        exposed = json.dumps([result, response.getheaders()]).lower()
        assert all(value not in exposed for value in sensitive), "client credential leaked in response"
        return response, result

    def inventory(session, expected):
        response, result = request(TOKEN_LIST, auth=session)
        assert response.getheader("Cache-Control") == "no-store"
        assert set(result) == {"tokens", "limit"} and result["limit"] == 8
        assert [row["id"] for row in result["tokens"]] == [item["id"] for item in expected]
        for row, item in zip(result["tokens"], expected):
            assert set(row) == {"id", "scope", "source", "issued_at", "expires"}
            assert row["source"] == "password" and row["scope"] == item["scope"]
            issued = datetime.fromisoformat(row["issued_at"])
            expires = datetime.fromisoformat(row["expires"])
            assert issued.tzinfo and expires.tzinfo and expires == datetime.fromisoformat(item["expires"].replace("Z", "+00:00"))
            assert timedelta(minutes=59) < expires - issued <= timedelta(hours=1, seconds=1)

    inventory(browser, [work, read])
    # A bearer can start a browser session for work, but cannot manage credentials.
    base = {"Origin": origin, "X-Compute-Console": "1", **submit}
    response, _ = request("/console/session", {}, 204, auth=base)
    derived, owner = customer_session(request, origin, response.getheader("Set-Cookie"))
    assert owner == account
    request("/console/session", status=204, auth=derived)
    # None uses the signed-in administrator's own cookie and view.
    for auth, status in (
        (None, 403),
        (derived, 403),
        (base, 401),
        ({key: value for key, value in browser.items() if key != VIEW}, 409),
        ({**browser, VIEW: derived[VIEW]}, 409),
        ({**browser, "Origin": "https://foreign.invalid"}, 400),
        ({key: value for key, value in browser.items() if key != "X-Compute-Console"}, 400),
    ):
        request(TOKEN_LIST, status=status, auth=auth)
        request(revoke, {}, status, auth=auth)
    request(revoke, {}, 400, auth={key: value for key, value in browser.items() if key != "Origin"})

    # Another password-backed customer cannot list or invalidate this account's tokens.
    other, other_account, _ = invite_customer(request, origin)
    assert other_account != account
    inventory(other, [])
    request(revoke, {}, 204, auth=other)
    inventory(browser, [work, read])
    request("/v1/me", auth=submit)
    request("/console/overview", auth=derived)

    for _ in range(2):
        request(revoke, {}, 204, auth=browser)
        inventory(browser, [read])
        request("/v1/me", status=403, auth=submit)
        request("/console/session", status=401, auth=derived)
        request("/console/overview", status=401, auth=derived)
        request("/console/session", {}, 401, auth=base)
        _, identity = request("/v1/me", auth=monitor)
        assert identity["tenant"] == account and identity["scope"] == "consumer_read"
    print("PASS client token inventory, customer isolation, selective and replayed revocation, session expiry")


def check_account_containment(request, origin, operator, admin):
    browser, account, login = invite_customer(request, origin)
    customer = "/console/admin/accounts/" + account
    base = {"Origin": origin, "X-Compute-Console": "1"}
    _, work = request("/console/client-token", {}, auth=browser)
    _, read = request("/console/client-token?access=read_only", {}, auth=browser)
    submit = {"Authorization": "Bearer " + work["token"]}
    monitor = {"Authorization": "Bearer " + read["token"]}
    for credential in (submit, monitor):
        request("/v1/me", auth=credential)
    response, _ = request("/console/session", {}, 204, auth={**base, **submit})
    derived, owner = customer_session(request, origin, response.getheader("Set-Cookie"))
    assert owner == account
    _, enrollment = request(customer + "/provider-enrollment", {})
    assert enrollment["pending"] == 1

    def check_access(disabled, sessions, tokens, enrollments):
        _, activity = request(customer + "/activity")
        access = activity["access"]
        assert access["disabled"] is disabled and access["sessions"] == sessions
        assert access["consumer_tokens"] == tokens and access["pending_enrollments"] == enrollments

    def check_revoked():
        for session in (browser, derived):
            request("/console/session", status=401, auth=session)
        for credential in (submit, monitor):
            request("/v1/me", status=403, auth=credential)
        request("/console/session", {}, 401, auth={**base, **submit})

    action = {"action": "contain_account"}
    for auth, status in (
        (base, 401),
        (browser, 403),
        (derived, 403),
        ({key: value for key, value in admin.items() if key != VIEW}, 409),
        ({**admin, VIEW: browser[VIEW]}, 409),
        ({**admin, "Origin": "https://foreign.invalid"}, 400),
        ({key: value for key, value in admin.items() if key != "Origin"}, 400),
    ):
        request(customer + "/manage", action, status, auth=auth)
    request(f"/console/admin/accounts/{operator}/manage", action, 422)
    check_access(False, 2, 2, 1)
    _, result = request(customer + "/manage", action)
    assert result == {"updated": True}
    check_access(True, 0, 0, 0)
    check_revoked()
    request("/console/password-session", login, 401, auth=base)
    _, history = request("/console/admin?kind=audit&related=" + account)
    event, = [row for row in history["records"] if row["event"] == "console.account_contained"]
    assert event["entity"] == account and event["details"] == {
        "operator": operator,
        "was_disabled": False,
        "sessions_removed": 2,
        "client_tokens_removed": 2,
        "enrollment_codes_removed": 1,
    }

    # Reactivation restores sign-in permission, never the previous credentials.
    request(customer + "/access", {"disabled": False})
    check_access(False, 0, 0, 0)
    check_revoked()
    response, _ = request("/console/password-session", login, 204, auth=base)
    fresh, owner = customer_session(request, origin, response.getheader("Set-Cookie"))
    assert owner == account
    _, issued = request("/console/client-token", {}, auth=fresh)
    _, identity = request("/v1/me", auth={"Authorization": "Bearer " + issued["token"]})
    assert identity["tenant"] == account and identity["scope"] == "consumer"
    check_access(False, 1, 1, 0)
    check_revoked()
    request(f"{TOKEN_LIST}/{issued['id']}/revoke", {}, 204, auth=fresh)
    request("/console/logout", {}, 204, auth=fresh)
    check_access(False, 0, 0, 0)
    print("PASS administrator containment, audit counts, durable credential revocation and fresh sign-in")


def check_database(protected, session, customer, account, operator):
    """Exercise the isolated admin area against this run's disposable customer only."""
    members = DATABASE + "/pool_members"
    passwords = DATABASE + "/console_passwords"
    pool = "https-" + secrets.token_hex(6)
    values = {"account": account, "pool": pool}
    add = {"action": "add", "values": values, "reason": "Verify membership " + pool}
    for table, event in (("accounts", "account.created"), ("console_passwords", "console.credentials_configured")):
        rows = protected(f"/console/admin?kind=audit&database_table={table}&related={operator}")["records"]
        record = next(row for row in rows if row["event"] == event)
        details = record["details"]
        assert details["source"] == "operator_cli" and details["database_login"] == "pool_runtime"
        assert details["table"] == table and set(details) <= {
            "source", "database_login", "table", "scope", "previous_scope",
        }
    print("PASS CLI actor and table history via administrator HTTPS session")

    # A restored database contains earlier runs' successful reads and writes.
    prior = protected("/console/admin?kind=audit")["records"]
    last_sequence = int(prior[0]["sequence"])
    # The default cookie belongs to the same operator, signed in outside /admin.
    for auth, status in (
        ({"X-Compute-Console": "1", "Origin": session["Origin"]}, 401),
        (None, 403),
        (customer, 403),
        ({key: value for key, value in session.items() if key != VIEW}, 409),
        ({**session, VIEW: customer[VIEW]}, 409),
        ({key: value for key, value in session.items() if key != "X-Compute-Console"}, 400),
        ({**session, "Origin": "https://foreign.invalid"}, 400),
    ):
        protected(DATABASE, status=status, auth=auth)
        protected(members + "?page=1", status=status, auth=auth)
        protected(members, add, status, auth=auth)
    protected(members, add, 400, auth={k: v for k, v in session.items() if k != "Origin"})

    schema = protected(DATABASE, auth=session)
    tables = {table["name"]: table for table in schema["tables"]}
    assert len(tables) == len(schema["tables"])
    assert set(tables["pool_members"]["actions"]) == {"add", "delete"}
    for name in ("console_sessions", "tokens"):
        assert tables[name]["actions"] == ["revoke"]
        fields = {column["name"] for column in tables[name]["columns"] if not column["redacted"]}
        assert fields == credential_fields(name)
    assert tables["console_passwords"]["actions"] == []
    columns = {column["name"]: column for column in tables["console_passwords"]["columns"]}
    assert columns["verifier"]["redacted"] is True and columns["verifier"]["type"]
    assert columns["account"]["redacted"] is False
    page = protected(passwords + "?page=1", auth=session)
    assert any(row["values"]["account"] == account for row in page["rows"])
    assert all("verifier" not in row["values"] for row in page["rows"])
    assert "$argon2" not in json.dumps(page).lower()
    protected(passwords, {**add, "values": {"account": account, "scope": "consumer"}}, 403, auth=session)

    def matching_rows():
        page = protected(members + "?page=1", auth=session)
        assert page["has_more"] is False  # Small fixture, including after restore.
        return [row for row in page["rows"] if row["values"] == values]

    assert not matching_rows()
    for reason in ("short", "x" * 241):
        protected(members, {**add, "reason": reason}, 422, auth=session)
    protected(members, add, 204, auth=session)
    row, = matching_rows()
    version = row["version"]
    assert isinstance(version, str) and version.isdecimal()
    delete = {"action": "delete", "values": values, "reason": "Remove membership " + pool}
    protected(members, delete, 422, auth=session)
    protected(members, {**delete, "version": str(int(version) + 1)}, 409, auth=session)
    assert matching_rows() == [row]
    delete["version"] = version
    protected(members, delete, 204, auth=session)
    protected(members, delete, 409, auth=session)
    assert not matching_rows()

    history = protected("/console/admin?kind=audit")
    events = [row for row in history["records"] if int(row["sequence"]) > last_sequence]
    for name, change in (("console.database_row_added", add), ("console.database_row_deleted", delete)):
        event, = [row for row in events if row["event"] == name and row["details"]["reason"] == change["reason"]]
        assert event["details"]["operator"] == operator and event["details"]["table"] == "pool_members"
    views = {
        row["details"]["table"] for row in events
        if row["event"] == "console.database_table_viewed" and row["details"]["operator"] == operator
    }
    assert {"pool_members", "console_passwords"} <= views
    filtered = protected("/console/admin?kind=audit&database_table=pool_members")["records"]
    assert filtered and all(row["details"]["table"] == "pool_members" for row in filtered)
    assert any(row["event"] == "console.database_change_rejected" for row in filtered)
    assert any(row["details"].get("before") == values and row["details"]["after"] is None for row in filtered)
    assert any(row["details"].get("after") == values and row["details"]["before"] is None for row in filtered)
    protected("/console/admin?kind=audit&database_table=unknown_table", status=400)
    limits = DATABASE + "/admission_limits"
    quota = {"tenant": account, "outstanding_tasks": "10", "schedules": "3"}
    create = {"action": "add", "values": quota, "reason": "Bound new requests"}
    protected(limits, {**create, "values": {**quota, "schedules": "0"}}, 422, auth=session)
    protected(limits, {**create, "values": {**quota, "tenant": operator}}, 403, auth=session)
    protected(limits, create, 204, auth=session)
    protected(limits, create, 409, auth=session)
    projection = protected(limits + "?page=1", auth=session)["rows"]
    version, = [r["version"] for r in projection if r["values"] == quota]
    protected(limits, {**create, "action": "delete", "version": version}, 204, auth=session)
    assert not any(r["values"] == quota for r in protected(limits + "?page=1", auth=session)["rows"])
    print("PASS dedicated admin sign-in, database access, redaction, versioned membership changes and audit")


def credential_fields(table):
    fields = {"management_id", "account", "scope", "expires", "issued_at"}
    return fields | {"consumed"} if table == "tokens" else fields


def check_database_revocations(request, protected, admin, customer, operator, account, sensitive):
    """Revoke only credentials created here. Rehearsals can include prior runs' sessions."""
    def watch(secret):
        sensitive.extend([secret, hashlib.sha256(secret.encode()).hexdigest()])

    _, issued = request("/console/client-token", {}, auth=customer)
    _, read = request("/console/client-token?access=read_only", {}, auth=customer)
    bearer = {"Authorization": "Bearer " + issued["token"]}
    monitor = {"Authorization": "Bearer " + read["token"]}
    watch(issued["token"])
    watch(read["token"])

    def open_session():
        before = {row["id"] for row in protected(SESSIONS, auth=customer)["sessions"]}
        auth = {**bearer, "Origin": admin["Origin"], "X-Compute-Console": "1"}
        response, _ = request("/console/session", {}, 204, auth=auth)
        session, owner = customer_session(request, admin["Origin"], response.getheader("Set-Cookie"))
        assert owner == account
        watch(session[VIEW])
        watch(session["Cookie"].split("=", 1)[1])
        added, = [row for row in protected(SESSIONS, auth=customer)["sessions"] if row["id"] not in before]
        assert added["method"] == "client_token"
        return session, added["id"]

    def lookup(table, identifier):
        # The restored database can contain enough other rows to cross a page boundary.
        for page in range(1, 5):
            result = protected(f"{DATABASE}/{table}?page={page}", auth=admin)
            for row in result["rows"]:
                assert set(row["values"]) == credential_fields(table)
                if row["values"]["management_id"] == identifier:
                    return row
            if not result["has_more"]:
                return None
        raise AssertionError("unexpected credential fixture size")

    def command(row):
        values = {key: row["values"][key] for key in ("management_id", "account", "scope")}
        return {"action": "revoke", "values": values, "version": row["version"],
                "reason": "Retire temporary credential " + values["management_id"]}

    def revoke(table, identifier, scope="consumer"):
        path = f"{DATABASE}/{table}"
        row = lookup(table, identifier)
        assert row["revocable"] is True
        change = command(row)
        assert change["values"] == {"management_id": identifier, "account": account, "scope": scope}
        if table == "tokens":
            assert row["values"]["consumed"] == "false"
            wrong = {**change["values"], "scope": "consumer_read" if scope == "consumer" else "consumer"}
            protected(path, {**change, "values": wrong}, 409, auth=admin)
        stale = {**change, "version": str(int(change["version"]) + 1)}
        protected(path, stale, 409, auth=admin)
        protected(path, change, 403, auth=customer)
        assert lookup(table, identifier) == row
        protected(path, change, 204, auth=admin)
        protected(path, change, 409, auth=admin)
        assert lookup(table, identifier) is None
        history = protected("/console/admin?kind=audit&database_table=" + table)
        event, = [item for item in history["records"] if item["event"] == "console.database_row_revoked"
                  and item["details"].get("reason") == change["reason"]]
        assert event["entity"] == account
        assert event["details"] == {"operator": operator, "table": table, "reason": change["reason"],
                                    "before": change["values"], "after": None}

    current = protected(SESSIONS, auth=admin)["sessions"][0]
    operator_row = lookup("console_sessions", current["id"])
    assert operator_row["values"]["scope"] == "admin" and not operator_row.get("revocable", False)
    protected(DATABASE + "/console_sessions", command(operator_row), 422, auth=admin)
    selected, target = open_session()
    dependent, sibling = open_session()
    revoke("console_sessions", target)
    protected("/console/session", status=401, auth=selected)
    protected("/console/session", status=204, auth=dependent)
    _, identity = request("/v1/me", auth=bearer)
    assert identity["tenant"] == account and identity["scope"] == "consumer"
    revoke("tokens", issued["id"])
    request("/v1/me", status=403, auth=bearer)
    protected("/console/session", status=401, auth=dependent)
    assert lookup("console_sessions", sibling) is None
    _, identity = request("/v1/me", auth=monitor)
    assert identity["tenant"] == account and identity["scope"] == "consumer_read"
    revoke("tokens", read["id"], "consumer_read")
    request("/v1/me", status=403, auth=monitor)
    protected("/console/session", status=204, auth=customer)
    print("PASS database revocation scopes, stale versions, session isolation, token cascade and audit")


def check_browser_sessions(request, admin, admin_login, operator):
    """Use separate cookies. A restored pool may have other active administrator sessions."""
    origin = admin["Origin"]
    base = {"X-Compute-Console": "1", "Origin": origin}
    # Share fixtures across checks to stay within the 12 credential requests per IP per minute.
    browser, account, login = invite_customer(request, origin, check_replay=False)
    response, page = request("/admin", auth={})
    assert response.getheader("Cache-Control") == "no-store"
    assert "<html" in page.lower() and "admin" in page.lower()
    response, _ = request(ADMIN_LOGIN, login, 401, auth=base)
    assert response.getheader("Set-Cookie") is None
    response, _ = request(ADMIN_LOGIN, admin_login, 204, auth=base)
    cookie = response.getheader("Set-Cookie")
    assert all(flag in cookie for flag in ("Secure", "HttpOnly", "SameSite=Strict"))
    second_admin = {**base, "Cookie": cookie.split(";", 1)[0]}
    _, overview = request("/console/overview", auth=second_admin)
    assert overview["scope"] == "admin" and overview["account"] == operator
    assert overview["admin_database"] is True
    second_admin[VIEW] = overview["session_view"]
    _, work = request("/console/client-token", {}, auth=browser)
    bearer = {"Authorization": "Bearer " + work["token"]}
    response, _ = request("/console/session", {}, 204, auth={**base, **bearer})
    derived, owner = customer_session(request, origin, response.getheader("Set-Cookie"))
    assert owner == account

    sensitive = [admin_login["password"], login["password"], work["token"]]
    for session in (admin, second_admin, browser, derived):
        sensitive.extend([session[VIEW], session["Cookie"].split("=", 1)[1]])
    sensitive.extend(hashlib.sha256(value.encode()).hexdigest() for value in tuple(sensitive))

    def protected(*args, **kwargs):
        response, result = request(*args, **kwargs)
        assert response.getheader("Cache-Control") == "no-store"
        exposed = json.dumps([result, response.getheaders()]).lower()
        assert all(value.lower() not in exposed for value in sensitive), "browser credential leaked"
        return result

    def inventory(session):
        result = protected(SESSIONS, auth=session)
        assert set(result) == {"sessions"}
        rows = result["sessions"]
        assert rows[0]["current"] is True and rows[0]["method"] == "password"
        assert all(row["current"] is False for row in rows[1:])
        assert len(rows) == len({row["id"] for row in rows})
        for row in rows:
            assert set(row) == {"id", "current", "method", "issued_at", "expires"}
            assert str(UUID(row["id"])) == row["id"]
            assert row["method"] in ("password", "client_token")
            expires = datetime.fromisoformat(row["expires"].replace("Z", "+00:00"))
            assert expires.tzinfo
            if row["issued_at"] is not None:
                issued = datetime.fromisoformat(row["issued_at"].replace("Z", "+00:00"))
                assert issued.tzinfo and issued < expires
        return {row["id"]: row["method"] for row in rows}

    check_database(protected, second_admin, browser, account, operator)
    check_database_revocations(request, protected, second_admin, browser, operator, account, sensitive)
    admins, customers = inventory(admin), inventory(browser)
    sibling = next(iter(inventory(second_admin)))
    assert sibling in admins and admins[sibling] == "password"
    assert not admins.keys() & customers.keys()
    assert list(customers.values()) == ["password", "client_token"]
    token_session = list(customers)[1]
    revoke = f"{SESSIONS}/{token_session}/revoke"
    for auth, status in (
        (base, 401),
        (derived, 403),
        ({key: value for key, value in browser.items() if key != VIEW}, 409),
        ({**browser, VIEW: admin[VIEW]}, 409),
        ({key: value for key, value in browser.items() if key != "X-Compute-Console"}, 400),
        ({**browser, "Origin": "https://foreign.invalid"}, 400),
    ):
        protected(SESSIONS, status=status, auth=auth)
        protected(revoke, {}, status, auth=auth)
    protected(revoke, {}, 400, auth={key: value for key, value in browser.items() if key != "Origin"})

    for session, foreign, target, victim, scope, method, entity in (
        (admin, browser, sibling, second_admin, "admin", "password", operator),
        (browser, admin, token_session, derived, "consumer", "client_token", account),
    ):
        before = inventory(session)
        current = next(iter(before))
        assert current != target
        path = f"{SESSIONS}/{target}/revoke"
        protected(f"{SESSIONS}/{current}/revoke", {}, 422, auth=session)
        protected(path, {}, 204, auth=foreign)
        request("/console/session", status=204, auth=victim)
        assert inventory(session) == before
        for _ in range(2):
            protected(path, {}, 204, auth=session)
            request("/console/session", status=401, auth=victim)
            protected(SESSIONS, status=401, auth=victim)
        if scope == "admin":
            protected(DATABASE, status=401, auth=victim)
            assert inventory(session) == {key: value for key, value in before.items() if key != target}
        history = protected("/console/admin?kind=audit&related=" + entity)
        event, = [row for row in history["records"] if row["event"] == "console.browser_session_revoked"
                  and row["details"]["session_id"] == target]
        assert event["entity"] == entity and event["details"] == {
            "session_id": target, "scope": scope, "method": method,
        }

    _, identity = request("/v1/me", auth=bearer)
    assert identity["tenant"] == account and identity["scope"] == "consumer"
    request(f"{TOKEN_LIST}/{work['id']}/revoke", {}, 204, auth=browser)
    request("/v1/me", status=403, auth=bearer)
    assert len(inventory(browser)) == 1
    request("/console/logout", {}, 204, auth=browser)
    protected(SESSIONS, status=401, auth=browser)
    protected(revoke, {}, 401, auth=browser)
    print("PASS browser session ownership, selective revocation, replay, audit and independent token access")


if __name__ == "__main__":
    check(Path(sys.argv[1]), int(sys.argv[2]))
