"""Rebuild the synthetic Depthmark Worker from the checked Linux demo and Rust sources."""
from hashlib import sha256
import json
from pathlib import Path
import re
import shutil
import subprocess
import time
import urllib.error
import urllib.request
from zipfile import ZipFile

ROOT = Path("../../..")
D = Path("../..") / "services/depthmarkd/src"
release = ROOT / "releases/depthmark-demo-linux-x64.zip"
demo = Path("depthmark-demo")
if sha256(release.read_bytes()).hexdigest() != "21af15a5430d3f0223d5174609480f597bfa41cf4699069f53b1c571ab620d37":
    raise SystemExit("Expected the verified Depthmark demo for f0667ef")
for folder in [demo, Path("public")]:
    if folder.exists():
        shutil.rmtree(folder)
with ZipFile(release) as archive:
    archive.extractall(".")
(demo / "depthmarkd").chmod(0o700)
shutil.copytree(demo / "web", "public")
for path in Path("public/_next/static/chunks/app/create").glob("*.js"):
    path.write_text(path.read_text().replace("http://127.0.0.1:8788", ""))
for path in Path("public/i").glob("*"):
    path.write_text(path.read_text().replace("http://127.0.0.1:3100/embed/", "https://depthmark.ansht.in/embed/"))


# Reuse only the computational code. The production service also depends on
# native HTTP, Solana and filesystem interfaces unavailable in a bare Wasm module.
def read(name):
    return (D / (name + ".rs")).read_text()


def write(name, text):
    Path("src/" + name + ".rs").write_text(text)


def function(text, declaration):
    start = text.index(declaration)
    return text[start:text.index("\n}", start) + 2] + "\n"


client = (ROOT / "rollup-kit/crates/feed-kit/src/client.rs").read_text()
write("client", "use anyhow::{bail,Result};use serde_json::Value;use serde::Deserialize;\n"
      + client[client.index("/// One row of `/coins/markets`"):client.index("/// What a token is, as")]
      + function(client, "pub fn unix_from_rfc3339"))
write("cg", read("cg").replace("use feed_kit::client", "use crate::client"))
write("history", read("history"))
write("rebalance", read("rebalance").replace("use feed_kit::solana::{pubkey, Pubkey};", "use crate::{pubkey,Pubkey};")
      .replace("use crate::chain::Weight;", "type Weight=(Pubkey,u16,u16);"))
write("snapshot", read("snapshot").split("/// A table for a terminal.")[0].replace("Quote, Sellable", "Sellable"))
reporter = read("reporter")
board = (Path("../..") / "programs/depthmark/src/board.rs").read_text()
confidence = re.search(r"pub const PRICE_CAPS: Caps = Caps \{\s+max_confidence_bps: (\d+)", board)[1]
write("reporter", "".join(line for line in reporter.splitlines(True)
                          if line.startswith(("pub const PRICE_SCALE:", "pub const DEFAULT_CONF_BPS:")))
      + function(reporter, "pub fn dispersion_bps")
      + function(reporter, "pub fn priceable").replace("PRICE_CAPS.max_confidence_bps", confidence))
write("build_history", function(read("http"), "pub async fn history_of"))
files = sorted((demo / "fixtures").glob("*.sample.json"))
write('source', '''use serde_json::{Value,json};
pub struct Source;
impl Source {
    pub async fn get(&self,path:&str,query:&[(&str,&str)])->anyhow::Result<Value>{
        let name=fixture_name(path,query).ok_or_else(||anyhow::anyhow!("No fixture."))?;
        let bytes=match name.as_str(){
''' + ''.join(f'            "{p.name}" => include_str!("../{p}"),\n' for p in files if not p.name.startswith(('rule.', 'jupiter-'))) + '''
            n if n.starts_with("trades.") => return Ok(json!({"data": []})),
            n if n.starts_with("ohlcv.") => return Ok(json!({"data":{"attributes":{"ohlcv_list":[]}}})),
            _=>anyhow::bail!("Choose a sample sector."),
        };
        Ok(serde_json::from_str(bytes)?)
    }
}
''' + function(read('source'), 'pub fn fixture_name'))

# Generate the public sample API from the release's local, fixture-only server.
data = {}
bind = "127.0.0.1:28923"
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def add(path):
    with opener.open("http://" + bind + path, timeout=5) as response:
        data[path] = json.load(response)
    return data[path]


with subprocess.Popen(["./depthmarkd", "demo", "--fixtures", "fixtures", "--bind", bind], cwd=demo, env={}) as server:
    try:
        for attempt in range(50):
            time.sleep(0.1)
            if server.poll() is not None:
                raise RuntimeError("Cannot start local sample service")
            try:
                indices = add("/api/indices")["indices"]
                break
            except urllib.error.URLError:
                if attempt == 49:
                    raise
        assert [row["id"] for row in indices] == [1, 2, 3]
        for entry in indices:
            path = "/api/index/" + str(entry["id"])
            index = add(path)["index"]
            add(path + "/week")
            add(path + "/history")
            for token in index["snapshot"]["tokens"]:
                add("/api/token/" + token["mint"])
    finally:
        server.terminate()
Path("sample.json").write_text(json.dumps(data, separators=(",", ":")))
subprocess.run(["cargo", "build", "--locked", "--release", "--target", "wasm32-unknown-unknown"], check=True)
