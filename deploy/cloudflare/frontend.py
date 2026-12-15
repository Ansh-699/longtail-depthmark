"""Capture a local Next.js production build as page shells: layout and loading state, no figures."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import time
import urllib.error
import urllib.request

# The fixture demo and the retired reserve estimator. Neither is ever deployed.
REFUSED = ("NEXT_PUBLIC_DEMO", "NEXT_PUBLIC_MARKET_DATA")
# What a shell must not say: each is the label of a build that is not this one.
FORBIDDEN = (b"Sample data", b"Market data", b"Read-only", b"Reserve estimate")


def settings():
    """The public settings of the hosted build. The program is the one the Worker relays for."""
    for name in REFUSED:
        if name in os.environ:
            raise SystemExit(f"{name} is set: unset it. The hosted site is built from the chain and the index service only.")
    worker = json.loads(Path("wrangler.json").read_text())["vars"]
    program = os.environ.get("NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID") or worker["DEPTHMARK_PROGRAM_ID"]
    if program != worker["DEPTHMARK_PROGRAM_ID"]:
        raise SystemExit("NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID differs from DEPTHMARK_PROGRAM_ID in wrangler.json: the site and its relay must use one program.")
    return {
        "NEXT_PUBLIC_CLIENT_DATA": "1",
        "NEXT_PUBLIC_SITE_URL": "https://depthmark.ansht.in",
        "NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID": program,
        "NEXT_PUBLIC_L1_RPC_URL": "https://api.devnet.solana.com",
        "NEXT_PUBLIC_ER_RPC_URL": "https://devnet-as.magicblock.app",
        # Empty until a relayer is funded: the site then offers "Preview a rule" and no publishing.
        "NEXT_PUBLIC_RELAYER": os.environ.get("NEXT_PUBLIC_RELAYER", ""),
        # Same origin: the Worker proxies /api to the index service.
        "NEXT_PUBLIC_API_URL": "",
        # Set empty so that a stray .env file cannot turn any of them on.
        "NEXT_PUBLIC_DEMO": "",
        "NEXT_PUBLIC_MARKET_DATA": "",
        "NEXT_PUBLIC_PRIVY_APP_ID": "",
    }


def capture():
    root = Path("../..")
    public = Path("public")
    site = "http://127.0.0.1:3123"
    env = {
        **{k: v for k, v in os.environ.items() if not k.startswith("NEXT_PUBLIC_")},
        "NEXT_TELEMETRY_DISABLED": "1",
        **settings(),
    }
    subprocess.run(["pnpm", "build:app"], env=env, cwd=root, check=True)
    subprocess.run(["bash", "scripts/check-bundle.sh"], cwd=root, check=True)
    pages = {path: path for path in ("/", "/create", "/methodology", "/docs")}
    # One shell for every index and one for every token: the browser reads the address bar.
    pages["/i/1"] = "/sector"
    pages["/token/So11111111111111111111111111111111111111112"] = "/token"
    if public.exists():
        shutil.rmtree(public)

    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with subprocess.Popen(["node_modules/.bin/next", "start", "-H", "127.0.0.1", "-p", "3123"],
                          cwd=root, env=env) as server:
        try:
            for attempt in range(100):
                if server.poll() is not None:
                    raise RuntimeError("Cannot start the production Next server")
                try:
                    with opener.open(site, timeout=10):
                        break
                except urllib.error.URLError:
                    if attempt == 99:
                        raise
                    time.sleep(0.1)
            for url, path in pages.items():
                for ext in ["html", "rsc"]:
                    headers = {"RSC": "1"} if ext == "rsc" else {}
                    request = urllib.request.Request(site + url, headers=headers)
                    with opener.open(request, timeout=12) as response:
                        mime = response.headers["Content-Type"]
                        assert mime.startswith("text/html" if ext == "html" else "text/x-component"), (url, mime)
                        body = response.read()
                    if ext == "html":
                        assert b"Data by CoinGecko API" in body, url
                    for label in FORBIDDEN:
                        assert label not in body, (url, ext, label.decode())
                    dest = public / ((path[1:] or "index") + "." + ext)
                    dest.parent.mkdir(exist_ok=True, parents=True)
                    dest.write_bytes(body)
        finally:
            server.terminate()
    static = root / ".next/static"
    for file in static.rglob("*"):
        assert not file.is_symlink()
        if not file.is_file():
            continue
        assert file.suffix in (".js", ".css", ".woff2"), file
        dest = public / "_next/static" / file.relative_to(static)
        dest.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(file, dest)
    shutil.copyfile(root / "app/icon.svg", public / "icon.svg")
    print("Captured", len(pages), "routes from the current Depthmark app")
