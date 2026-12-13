"""Build the public market reader without a live key or captured market values."""
from pathlib import Path
import re
import subprocess
from frontend import capture

D = Path("../..") / "services/depthmarkd/src"

def read(name):
    return (D / (name + ".rs")).read_text()


def write(name, text):
    Path("src/" + name + ".rs").write_text(text)


def function(text, declaration):
    start = text.index(declaration)
    return text[start:text.index("\n}", start) + 2] + "\n"


write("history", read("history"))
write("rebalance", read("rebalance").replace("use feed_kit::solana::{pubkey, Pubkey};", "use crate::{pubkey,Pubkey};")
      .replace("use crate::chain::Weight;", "type Weight=(Pubkey,u16,u16);"))
reporter = read("reporter")
board = (Path("../..") / "programs/depthmark/src/board.rs").read_text()
confidence = re.search(r"pub const PRICE_CAPS: Caps = Caps \{\s+max_confidence_bps: (\d+)", board)[1]
write("reporter", "".join(line for line in reporter.splitlines(True)
                          if line.startswith(("pub const PRICE_SCALE:", "pub const DEFAULT_CONF_BPS:")))
      + function(reporter, "pub fn dispersion_bps")
      + function(reporter, "pub fn priceable").replace("PRICE_CAPS.max_confidence_bps", confidence))
subprocess.run(["cargo", "build", "--locked", "--release", "--target", "wasm32-unknown-unknown"], check=True)
capture()
