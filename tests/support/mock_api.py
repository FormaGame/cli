"""Disposable Forma v1 fixture. Only binds IPv4 loopback. Never use real credentials."""
import argparse
import contextlib
import hashlib
import json
import os
import re
import stat
import tempfile
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

accounts = {"alice", "bob", "eve"}
sessions = {"Bearer forma_mock_" + user: user for user in accounts}
organizations = {"studio": {"alice": "owner", "bob": "reader"}}
invites = {}
catalog = {"studio.base": {}, "studio.game": {"studio.base": "^1.0"}}
roles = ("client", "server", "full")
records = {}
signatures = {}
listing = dict(id="studio.game", name="Studio Game", publisher="studio",
               description="Local multiplayer game and shared base resource",
               category="games", license="fixture-v1", price=0, role="client",
               terms="Local evaluation only. No redistribution.", includes=sorted(catalog))
owners = set()


class Objects:
    """Only approved fixture digests have a route. Never resolve a caller-supplied path."""
    def __init__(self, root):
        root.mkdir(mode=0o700, exist_ok=True)
        if not stat.S_ISDIR(root.lstat().st_mode):
            raise ValueError("expected real store directory")
        self.root = root

    def read(self, release):
        path = self.root / release["sha256"]
        if not stat.S_ISREG(path.lstat().st_mode):
            raise ValueError("expected regular object")
        with path.open("rb") as stream:
            data = stream.read(release["size"] + 1)
        self.validate(release, data)
        return data

    @staticmethod
    def validate(release, data):
        if len(data) != release["size"] or hashlib.sha256(data).hexdigest() != release["sha256"]:
            raise ValueError("untrusted or damaged object")

    def put(self, release, data):
        self.validate(release, data)
        with tempfile.NamedTemporaryFile(dir=self.root) as staged:
            staged.write(data)
            staged.flush()
            os.fsync(staged.fileno())
            try:
                os.link(staged.name, self.root / release["sha256"])
            except FileExistsError:
                self.read(release)  # Exact retries succeed. Never overwrite a damaged object.


def load(root, seed):
    approved = json.loads((root / "approved.json").read_text())
    for package, dependencies in catalog.items():
        for role in roles:
            suffix = "" if role == "full" else "-" + role
            path = root / package.split(".")[1] / "dist" / (package + "-1.0.0" + suffix + ".forma")
            release = dict(approved[path.name], dependencies=dependencies, yanked=False)
            if not re.fullmatch("[0-9a-f]{64}", release["sha256"]):
                raise ValueError("invalid fixture digest")
            if seed:
                with path.open("rb") as source:
                    objects.put(release, source.read(release["size"] + 1))
            signatures[package, role] = release.pop("signature")
            records[package, role] = {
                "schema": 1, "id": package, "organization": "studio",
                "role": role, "kind": "resource", "visibility": "private",
                "versions": {"1.0.0": release},
            }


def allowed(account, package, role):
    member = organizations["studio"].get(account)
    return (member in ("owner", "developer") or
            (role == "client" and (member == "reader" or
             (account in owners and package in listing["includes"]))))


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, data=None, status=200):
        binary = isinstance(data, bytes)
        body = data if binary else json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/octet-stream" if binary else "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def handle_api(self):
        key = self.headers.get("Authorization")
        account = sessions.get(key)
        if not account:
            return self.reply(status=401)
        if not re.fullmatch(r"/v1/[a-z0-9./-]+", self.path):
            return self.reply(status=404)
        parts = self.path[4:].split("/")
        method = self.command
        print(method, self.path, flush=True)
        if parts == ["me"] and method == "GET":
            return self.reply({"account": account})
        if parts == ["revoke"] and method == "POST":
            del sessions[key]
            return self.reply()
        if parts[0] == "orgs":
            return self.org(method, parts[1:], account)
        if parts[0] == "marketplace":
            return self.marketplace(method, parts[1:], account)
        if parts == ["packages"] and method == "GET":
            return self.reply(sorted(p for p in catalog if allowed(account, p, "client")))
        if len(parts) < 3 or parts[1] not in catalog or parts[-1] not in roles:
            return self.reply(status=404)
        package, role = parts[1], parts[-1]
        if not allowed(account, package, role):
            return self.reply(status=404)
        record = records[package, role]
        if method == "GET" and len(parts) == 3 and parts[0] == "packages":
            return self.reply(record)
        if len(parts) != 4 or parts[2] not in record["versions"]:
            return self.reply(status=404)
        release = record["versions"][parts[2]]
        if method == "GET" and parts[0] == "signatures":
            return self.reply(signatures[package, role])
        if parts[0] != "artifacts":
            return self.reply(status=404)
        try:
            if method == "GET":
                return self.reply(objects.read(release))
            if method == "PUT" and organizations["studio"].get(account) == "owner":
                if self.headers.get("Content-Length") != str(release["size"]) or self.headers.get("Transfer-Encoding"):
                    return self.reply(status=400)
                objects.put(release, self.rfile.read(release["size"]))
                return self.reply()
        except FileNotFoundError:
            return self.reply(status=404)
        except (ValueError, OSError):
            return self.reply(status=409)
        return self.reply(status=403)

    do_GET = do_POST = do_DELETE = do_PUT = handle_api

    def marketplace(self, method, parts, account):
        item = listing["id"]
        if method == "GET":
            if not parts:
                return self.reply([listing])
            if parts == ["library"]:
                return self.reply([listing] if account in owners else [])
            if parts == [item]:
                return self.reply(listing)
        if method == "POST" and parts == [item, "acquire", listing["license"]]:
            if listing["price"] != 0:
                return self.reply(status=403)
            owners.add(account)
            return self.reply()
        if method == "DELETE" and parts == [item]:
            owners.discard(account)
            return self.reply()
        return self.reply(status=404)

    def org(self, method, parts, account):
        if not parts and method == "GET":
            return self.reply({n: m[account] for n, m in organizations.items() if account in m})
        if not parts or not re.fullmatch(r"[a-z0-9][a-z0-9-]{0,62}", parts[0]):
            return self.reply(status=400)
        name = parts[0]
        if len(parts) == 1 and method == "POST":
            if name in organizations or name in ("forma", "formagame"):
                return self.reply(status=409)
            organizations[name] = {account: "owner"}
            return self.reply()
        members = organizations.get(name)
        if not members:
            return self.reply(status=404)
        if parts[1:] == ["accept"] and method == "POST" and (name, account) in invites:
            members[account] = invites.pop((name, account))
            return self.reply()
        if account not in members:
            return self.reply(status=404)
        if parts[1:] == ["members"] and method == "GET":
            return self.reply(members)
        if members[account] != "owner":
            return self.reply(status=403)
        if len(parts) == 4 and method == "POST" and parts[1] == "invites":
            _, _, user, role = parts
            if user not in accounts or user in members or (name, user) in invites or role not in ("reader", "developer"):
                return self.reply(status=409)
            invites[name, user] = role
            return self.reply()
        if len(parts) == 3 and method == "DELETE" and parts[1] == "members":
            user = parts[2]
            if user != account and (user in members or (name, user) in invites):
                members.pop(user, None)
                invites.pop((name, user), None)
                return self.reply()
        return self.reply(status=403)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("root", type=Path)
    parser.add_argument("--store", type=Path)
    parser.add_argument("--no-seed", action="store_true")
    args = parser.parse_args()
    storage = contextlib.nullcontext(args.store) if args.store else tempfile.TemporaryDirectory()
    with storage as scratch:
        objects = Objects(Path(scratch))
        load(args.root, not args.no_seed)
        with HTTPServer(("127.0.0.1", 0), Handler) as server:
            print("http://127.0.0.1:" + str(server.server_port), flush=True)
            server.serve_forever()
