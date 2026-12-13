"""Capture a local Next.js production build with no embedded market prices."""

import os
from pathlib import Path
import shutil
import subprocess
import time
import urllib.error
import urllib.request


def capture():
    root = Path("../..")
    public = Path("public")
    site = "http://127.0.0.1:3123"
    # Explicit public settings keep RPC and sign-in configuration out of the read-only build.
    env = {
        **{k: v for k, v in os.environ.items() if not k.startswith("NEXT_PUBLIC_")},
        "NEXT_TELEMETRY_DISABLED": "1",
        "NEXT_PUBLIC_DEMO": "1",
        "NEXT_PUBLIC_API_URL": "",
        "NEXT_PUBLIC_MARKET_DATA": "1",
        "NEXT_PUBLIC_SITE_URL": "https://depthmark.ansht.in",
        "NEXT_PUBLIC_ER_RPC_URL": "",
        "NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID": "",
        "NEXT_PUBLIC_PRIVY_APP_ID": "",
        "NEXT_PUBLIC_L1_RPC_URL": "",
        "NEXT_PUBLIC_RELAYER": "",
    }
    subprocess.run(["pnpm", "build:app"], env=env, cwd=root, check=True)
    subprocess.run(["bash", "scripts/check-bundle.sh"], cwd=root, check=True)
    pages = {path: path for path in ("/", "/create", "/methodology")}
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
                        assert b"Market data" in body and b"Sample data" not in body, url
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
