"""Exercise the actual LNbits extension manager in a disposable FakeWallet server."""

import asyncio
import hashlib
import json
import os
from pathlib import Path
import secrets
import socket
import sys
import tempfile
from zipfile import ZipFile
import httpx
import uvicorn

ROOT = Path(__file__).resolve().parents[1]
CORE = Path(os.environ["LNBITS_CORE_PATH"]).resolve()
CONFIG = json.loads((ROOT / "config.json").read_text())
EXT, VERSION = (CONFIG["id"], CONFIG["version"])
ZIP = ROOT / "dist" / f"{EXT}-{VERSION}.zip"
REGISTRY = "https://raw.githubusercontent.com/lnbits/lnbits-extensions-wasm/main/extensions-dev.json"
PUBLISHED = False
SOURCE = REGISTRY if PUBLISHED else "https://fixtures.invalid/extensions-dev.json"
ORIGINAL = None
ORIGINAL_MANIFEST = "https://fixtures.invalid/python.json"


def local_artifacts():
    """Only substitute external fixture bytes. The installer checks the digest."""
    from lnbits.core.models import extensions
    from wasmtime import Engine
    from wasmtime.component import Component

    with ZipFile(ZIP) as archive:
        engine = Engine()
        module = Component(engine, archive.read(f"{EXT}/" + CONFIG["wasm"]["module"]))
        exports = module.type.exports(engine)
        for export in CONFIG["wasm"]["exports"]:
            assert export["name"] in exports, export
    archive_url = f"https://fixtures.invalid/{ZIP.name}"
    details_url = "https://fixtures.invalid/config.json"
    release = dict(
        CONFIG,
        archive=archive_url,
        details_link=details_url,
        hash=hashlib.sha256(ZIP.read_bytes()).hexdigest(),
        repo=f"https://github.com/lnbits/{EXT}",
    )
    metadata = {SOURCE: {"extensions": [release]}, details_url: CONFIG}
    archives = {archive_url: ZIP}

    async def fetch(url, error_msg):
        return metadata[url]

    async def download(url, save_path):
        save_path.write_bytes(archives[url].read_bytes())

    extensions.extension_metadata_get = fetch
    extensions.download_url_async = download


async def run_tests(base):
    manager = "/api/v1/extension"
    endpoint = f"{manager}/{EXT}"
    async with httpx.AsyncClient(base_url=base, timeout=90, trust_env=False) as api:
        password = secrets.token_hex(18)
        login = await api.put(
            "/api/v1/auth/first_install",
            json={
                "username": "extension_admin",
                "password": password,
                "password_repeat": password,
                "first_install_token": "",
            },
        )
        token = login.raise_for_status().json()["access_token"]
        api.headers["Authorization"] = f"Bearer {token}"
        releases = (await api.get(endpoint + "/releases")).raise_for_status().json()
        matches = [
            r
            for r in releases
            if r["version"] == VERSION and r["source_repo"] == SOURCE
        ]
        assert len(matches) == 1, releases
        release = matches[0]
        assert release["hash"] == hashlib.sha256(ZIP.read_bytes()).hexdigest()
        assert {p["id"] for p in release["permissions"]} == {
            p["id"] for p in CONFIG["permissions"]
        }
        response = await api.post(
            manager,
            json={
                "ext_id": EXT,
                "archive": release["archive"],
                "source_repo": SOURCE,
                "version": VERSION,
                "permissions": release["permissions"],
            },
        )
        if response.is_error:
            raise RuntimeError(
                f"Install failed ({response.status_code}) {response.text[:400]}"
            )
        for action in ("deactivate", "activate", "enable"):
            result = await api.put(f"{endpoint}/{action}")
            assert result.raise_for_status().json()["success"], action
        print("Verified installation, permissions and reactivation", EXT, flush=True)
        url = "/api/v1/ext/" + EXT
        wallet = (
            (await api.post("/api/v1/wallet", json={"name": "Test"}))
            .raise_for_status()
            .json()
        )

        async def call(method, route, payload=None):
            result = await api.request(method, url + route, json=payload)
            if result.is_error:
                raise RuntimeError(
                    f"{EXT} {route}: {result.status_code} {result.text[:300]}"
                )
            return result.json()

        board = await call("GET", "/dashboard")
        assert "entries" in board, board
        data = dict(
            action="create",
            title="Fixture",
            wallet=wallet["id"],
            origin=base,
            description="Test",
            currency="SAT",
            switches=[
                dict(pin=17, duration=500, amount=10, comment=True),
                dict(pin=5, duration=150, amount=5, variable=True, label="Fan"),
            ],
        )
        entry = await call("POST", "/manage", data)
        assert entry["active"], entry
        device_id = entry["id"]
        request = dict(id=device_id, revision=entry["revision"])
        path = "/view/" + device_id
        submit = "/submit/" + device_id
        poll = "/poll/" + device_id
        lnurl = "/lnurl/" + device_id
        shown = await call("GET", path)
        assert len(shown["switches"]) == 2
        assert {
            "wallet",
            "secret",
            "k1",
            "deviceHash",
            "trigger",
            "revision",
        }.isdisjoint(shown)
        assert not shown["online"]

        async def rejected(route, payload):
            result = await api.post(url + route, json=payload)
            assert result.status_code == 400, result.status_code

        await rejected(submit, dict(pin=17))
        pair = await call("POST", "/manage", dict(action="pair", **request))
        assert pair["token"] not in str(await call("GET", "/dashboard"))
        await rejected(poll, dict(token="0" * 64, sequence=1))
        auth = dict(token=pair["token"], sequence=1)
        assert await call("POST", poll, auth) == dict(sequence=1, command=None)
        await rejected(poll, auth)
        await rejected(submit, dict(pin=17, sats=11))
        await rejected(submit, dict(pin=5, sats=501))
        await rejected(submit, dict(pin=6))
        quote = await call("GET", lnurl + "?pin=5")
        assert quote["minSendable"] == 5000 and quote["maxSendable"] == 500000
        assert quote["callback"].endswith("?pin=5")
        variable = (await api.get(quote["callback"] + "&amount=10000")).json()
        assert variable["pr"] and variable["disposable"]
        sale = await call("POST", submit, dict(pin=17, sats=10, comment="Good"))
        assert sale["pr"], sale
        status = await call("GET", "/receipt/" + sale["id"])
        assert status["status"] == "pending", status
        assert not (await call("POST", poll, dict(auth, sequence=2)))["command"]
        payer = (
            (await api.post("/api/v1/wallet", json={"name": "Payer"}))
            .raise_for_status()
            .json()
        )
        (
            await api.put(
                "/users/api/v1/balance", json={"id": payer["id"], "amount": 5000}
            )
        ).raise_for_status()
        async with httpx.AsyncClient(
            base_url=base,
            headers={"X-Api-Key": payer["adminkey"]},
            trust_env=False,
            timeout=30,
        ) as buyer:
            (
                await buyer.post(
                    "/api/v1/payments", json={"out": True, "bolt11": sale["pr"]}
                )
            ).raise_for_status()
        for attempt in range(25):
            status = await call("GET", "/receipt/" + sale["id"])
            if status["status"] == "paid":
                break
            await asyncio.sleep(0.1)
        assert status["status"] == "paid", status
        assert status == await call("GET", "/receipt/" + sale["id"])
        command = (await call("POST", poll, dict(auth, sequence=3)))["command"]
        assert command["id"] == sale["id"] and command["pin"] == 17
        assert command["duration"] == 500 and command["comment"] == "Good"
        await rejected(poll, dict(auth, sequence=3))
        ack = dict(auth, sequence=4, ack=command["id"])
        assert not (await call("POST", poll, ack))["command"]
        assert (await call("GET", "/receipt/" + sale["id"]))["delivery"] == "confirmed"
        await rejected(poll, dict(ack, sequence=5))
        async with httpx.AsyncClient(
            base_url=base, headers={"X-Api-Key": payer["adminkey"]}, trust_env=False
        ) as buyer:
            (
                await buyer.post(
                    "/api/v1/payments", json={"out": True, "bolt11": variable["pr"]}
                )
            ).raise_for_status()
        assert (await call("GET", "/receipt/" + variable["id"]))["status"] == "paid"
        scaled = (await call("POST", poll, dict(auth, sequence=5)))["command"]
        assert scaled["duration"] == 300 and scaled["pin"] == 5
        assert not (await call("POST", poll, dict(auth, sequence=6)))["command"]
        current = (await call("GET", "/dashboard"))["entries"][0]
        request = dict(id=device_id, revision=current["revision"])
        trigger = dict(action="trigger", pin=17, trigger=current["trigger"], **request)
        await call("POST", "/manage", trigger)
        await rejected("/manage", trigger)
        assert (await call("POST", poll, dict(auth, sequence=7)))["command"][
            "pin"
        ] == 17
        print("Verified authenticated, single-use commands and replay rejection")
        pwd = "fake-activation-password"
        salt = secrets.token_hex(32)
        proof = hashlib.pbkdf2_hmac("sha256", pwd.encode(), salt.encode(), 600000)
        digest = hashlib.sha256(proof).hexdigest()
        updated = await call(
            "POST",
            "/manage",
            dict(data, action="edit", salt=salt, passwordHash=digest, **request),
        )
        assert (await call("GET", lnurl + "?pin=5"))["status"] == "ERROR"
        await call("POST", poll, dict(auth, sequence=8))
        await rejected(submit, dict(pin=5, proof="0" * 64))
        await rejected(submit, dict(pin=5))
        assert (await call("POST", submit, dict(pin=5, proof=proof.hex())))["pr"]
        assert digest not in str(await call("GET", path))
        assert pwd not in str(await call("GET", "/dashboard"))
        assert proof.hex() not in str(await call("GET", "/dashboard"))
        assert (
            "ERROR"
            == (await call("GET", f"/callback/{device_id}?pin=5&amount=5000"))["status"]
        )
        edited = await call(
            "POST",
            "/manage",
            dict(
                data,
                action="edit",
                id=device_id,
                revision=updated["revision"],
                removePassword=True,
                currency="USD",
            ),
        )
        assert (await call("GET", lnurl + "?pin=5"))["minSendable"] == 5000000
        reverted = await call(
            "POST",
            "/manage",
            dict(data, action="edit", id=device_id, revision=edited["revision"]),
        )
        simulator = await call(
            "POST",
            "/manage",
            dict(action="pair", id=device_id, revision=reverted["revision"]),
        )
        await rejected(poll, dict(auth, sequence=9))
        print("Verified password gate, fiat pricing and pairing rotation")
        print("Verified settlement and stable receipt", EXT, flush=True)
        print("Verified owner and public routes", EXT, flush=True)
        browser = await asyncio.create_subprocess_exec(
            "node",
            "dev/browser.mjs",
            cwd=ROOT,
            env=dict(
                os.environ,
                BASE_URL=base,
                ADMIN_TOKEN=token,
                ENTRY_ID=entry["id"],
                SIM_TOKEN=simulator["token"],
            ),
        )
        if await browser.wait():
            raise RuntimeError("Browser verification failed")


async def test_server(data):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
        base = f"http://127.0.0.1:{port}"
        os.environ.update(
            HOST="127.0.0.1",
            PORT=str(port),
            LNBITS_BASEURL=base,
            LNBITS_BACKEND_WALLET_CLASS="FakeWallet",
            LNBITS_ADMIN_UI="true",
            LNBITS_ALLOW_NEW_ACCOUNTS="true",
            LNBITS_DATA_FOLDER=data,
            LNBITS_DATABASE_URL="",
            LNBITS_EXTENSIONS_PATH=data,
            LNBITS_WASM_EXTENSIONS_PATH=f"{data}/wasm_extensions",
            LNBITS_EXTENSIONS_MANIFESTS=json.dumps(
                [ORIGINAL_MANIFEST] if ORIGINAL else []
            ),
            LNBITS_EXTENSIONS_DEFAULT_INSTALL="[]",
            LNBITS_WASM_EXTENSIONS_MANIFESTS=json.dumps([SOURCE]),
            AUTH_HTTPS_ONLY="false",
            DEBUG="false",
            LNBITS_ENABLE_LOG_TO_FILE="false",
        )
        os.chdir(CORE)
        sys.path.insert(0, str(CORE))
        from lnbits.app import create_app
        from lnbits.settings import settings

        assert Path(settings.lnbits_path).resolve() == CORE / "lnbits"
        assert settings.lnbits_backend_wallet_class == "FakeWallet"
        if not PUBLISHED:
            local_artifacts()
        from lnbits.core import tasks
        from lnbits.utils import exchange_rates

        async def test_price(currency):
            return 100000.0

        async def test_rates(currency):
            return [("fixture", 100000.0)]

        tasks.btc_price_from_aggregator = exchange_rates.btc_price_from_aggregator = (
            test_price
        )
        tasks.btc_rates = exchange_rates.btc_rates = test_rates
        server = uvicorn.Server(uvicorn.Config(create_app(), log_level="warning"))
        serving = asyncio.create_task(server.serve(sockets=[sock]))
        try:
            async with asyncio.timeout(90):
                while not server.started:
                    if serving.done():
                        raise RuntimeError("Core failed to start")
                    await asyncio.sleep(0.05)
            await run_tests(base)
        finally:
            server.should_exit = True
            await asyncio.wait_for(serving, 15)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as data:
        asyncio.run(test_server(data))
