#!/usr/bin/env python3
"""Build the site's /docs page from docs/README.md.

Every Mermaid block is rendered to SVG with mermaid-cli, its colours replaced by
the site's CSS variables (app/globals.css) so the diagram follows the light and
dark theme, and its labels measured in Geist, the site's font. The markdown
becomes HTML through python-markdown. The result is app/docs/content.ts, which
app/docs/page.tsx renders: no Mermaid or markdown code runs in the browser.

    python3 scripts/build-docs.py

Needs python3 with `markdown`, npx (it fetches @mermaid-js/mermaid-cli@11) and
Chrome (`CHROME`, default /usr/bin/google-chrome). Scratch files go to
`DOCS_TMP` (default /var/tmp/longtail-clean/depthmark-docs). A diagram that
does not render stops the build.
"""
import html
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

import markdown

ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "docs/README.md"
OUT = ROOT / "app/docs/content.ts"
TMP = Path(os.environ.get("DOCS_TMP", "/var/tmp/longtail-clean/depthmark-docs"))
CHROME = os.environ.get("CHROME", "/usr/bin/google-chrome")
REPO = "https://github.com/Ansh-699/longtail-depthmark/blob/main/"
RENDER_FONT = "Geist, Arial, sans-serif"
PAGE_FONT = "var(--geist), Geist, 'Helvetica Neue', Arial, sans-serif"

# Mermaid theme variable -> site colour token. Each gets a placeholder colour
# for the render, swapped for var(--token) afterwards.
TOKENS = {
    "panel": ["background", "primaryColor", "mainBkg", "nodeBkg", "actorBkg", "labelBoxBkgColor", "stateBkg",
              "edgeLabelBackground", "labelBackgroundColor", "altBackground"],
    "raise": ["secondaryColor", "tertiaryColor", "clusterBkg", "compositeBackground", "activationBkgColor",
              "innerEndBackground"],
    "line-2": ["primaryBorderColor", "secondaryBorderColor", "tertiaryBorderColor", "nodeBorder", "clusterBorder",
               "actorBorder", "labelBoxBorderColor", "activationBorderColor", "stateBorder", "compositeBorder"],
    "ink": ["primaryTextColor", "secondaryTextColor", "tertiaryTextColor", "textColor", "titleColor", "nodeTextColor",
            "actorTextColor", "signalTextColor", "labelTextColor", "loopTextColor", "stateLabelColor",
            "specialStateColor", "transitionLabelColor", "compositeTitleBackground"],
    "muted": ["lineColor", "signalColor", "actorLineColor", "transitionColor", "defaultLinkColor", "arrowheadColor"],
    "chip": ["noteBkgColor"],
    "accent": ["noteBorderColor"],
    "ink-2": ["noteTextColor"],
    "on-ink": ["sequenceNumberColor"],
}
PLACEHOLDER = {token: f"#0{i:x}0{i:x}0{i:x}" for i, token in enumerate(TOKENS, start=1)}


def config():
    variables = {"darkMode": False, "fontFamily": RENDER_FONT, "fontSize": "15px"}
    for token, names in TOKENS.items():
        for name in names:
            variables[name] = PLACEHOLDER[token]
    return {"theme": "base", "themeVariables": variables,
            "flowchart": {"curve": "basis", "padding": 14, "nodeSpacing": 34, "rankSpacing": 46},
            "sequence": {"mirrorActors": False, "actorMargin": 24, "width": 112, "messageMargin": 26, "boxMargin": 8}}


def render(blocks):
    """Each block to an SVG string, through mermaid-cli with Geist visible to Chrome."""
    TMP.mkdir(parents=True, exist_ok=True)
    fonts = TMP / "fonts"
    fonts.mkdir(exist_ok=True)
    # Chrome finds fonts for the render through fontconfig, which wants a TTF: Next ships Geist as one.
    geist = ROOT / "node_modules/next/dist/compiled/@vercel/og/Geist-Regular.ttf"
    shutil.copyfile(geist, fonts / geist.name)
    (TMP / "fonts.conf").write_text(f"""<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<fontconfig>
  <include ignore_missing="yes">/etc/fonts/fonts.conf</include>
  <dir>{fonts}</dir>
  <cachedir>{TMP / "fontcache"}</cachedir>
</fontconfig>
""")
    (TMP / "puppeteer.json").write_text(json.dumps({"executablePath": CHROME, "args": ["--no-sandbox", "--headless=new"]}))
    (TMP / "mermaid.json").write_text(json.dumps(config()))
    env = {**os.environ, "PUPPETEER_SKIP_DOWNLOAD": "1", "FONTCONFIG_FILE": str(TMP / "fonts.conf")}
    svgs = []
    for n, block in enumerate(blocks, start=1):
        src, dst = TMP / f"diagram-{n}.mmd", TMP / f"diagram-{n}.svg"
        src.write_text(block)
        dst.unlink(missing_ok=True)
        subprocess.run(["npx", "-y", "@mermaid-js/mermaid-cli@11", "-q", "-p", str(TMP / "puppeteer.json"),
                        "-c", str(TMP / "mermaid.json"), "-b", "transparent", "-I", f"docs-diagram-{n}",
                        "-i", str(src), "-o", str(dst)], env=env, check=True)
        svgs.append(themed(dst.read_text(), n))
    return svgs


def themed(svg, n):
    """Swap the placeholder colours for the site's variables and the render font for the page's."""
    svg = re.sub(r"<\?xml[^>]*>\s*", "", svg)
    for token, colour in PLACEHOLDER.items():
        # A presentation attribute cannot hold var(): move it into a style.
        svg = re.sub(rf'\s(fill|stroke)="{colour}"', rf' style="\1:var(--{token})"', svg, flags=re.I)
        svg = re.sub(re.escape(colour), f"var(--{token})", svg, flags=re.I)
        # Mermaid writes some of them back as rgb() or rgba().
        i = int(colour[2], 16)
        svg = re.sub(rf"rgb\({i}, ?{i}, ?{i}\)", f"var(--{token})", svg)
        svg = re.sub(rf"rgba\({i}, ?{i}, ?{i}, ?([\d.]+)\)",
                     lambda m: f"color-mix(in srgb,var(--{token}) {float(m.group(1)) * 100:.0f}%,transparent)", svg)
    svg = svg.replace(RENDER_FONT, PAGE_FONT).replace(RENDER_FONT.replace(", ", ","), PAGE_FONT)
    left = set(re.findall(r"#[0-9a-fA-F]{6}\b|#[0-9a-fA-F]{3}\b|rgba?\([^)]*\)|hsla?\([^)]*\)", svg))
    # Presentation attributes the diagram's own stylesheet overrides, and styles of looks this page does not use.
    left -= {"#000", "#fff", "#000000", "#ffffff", "#666", "#999", "#eaeaea", "#EDF2AE", "#e0e0e0",
             "rgba(185,185,185,1)", "rgb(0 0 0 / 0.4)", "rgba(0,0,0,0.2)"}
    if left:
        print(f"diagram {n}: colours outside the site's palette: {sorted(left)}", file=sys.stderr)
    width = float(re.search(r'viewBox="[\d.-]+ [\d.-]+ ([\d.]+)', svg).group(1))
    # Natural size on a wide screen; on a phone the figure scrolls sideways rather than shrink below 760 px.
    svg = re.sub(r'style="max-width: [\d.]+px;[^"]*"',
                 f'style="max-width:{width:.0f}px;min-width:{min(width, 760):.0f}px"', svg, count=1)
    return svg


def link(href):
    if re.match(r"^(https?:|mailto:|#)", href):
        return href
    path = os.path.normpath(os.path.join("docs", href))
    return REPO + path


def build():
    text = SOURCE.read_text()
    blocks = re.findall(r"```mermaid\n(.*?)```", text, flags=re.S)
    svgs = render(blocks)
    for n, _ in enumerate(blocks, start=1):
        text = re.sub(r"```mermaid\n.*?```", f"\nDOCSFIGURE{n}\n", text, count=1, flags=re.S)
    md = markdown.Markdown(extensions=["tables", "fenced_code", "toc"])
    body = md.convert(text)
    for n, svg in enumerate(svgs, start=1):
        figure = f'<figure class="docs-figure" role="img">{svg}</figure>'
        body = body.replace(f"<p>DOCSFIGURE{n}</p>", figure)
    assert "DOCSFIGURE" not in body
    body = re.sub(r'href="([^"]+)"', lambda m: f'href="{html.escape(link(html.unescape(m.group(1))))}"', body)
    body = body.replace("<table>", '<div class="table-scroll"><table>').replace("</table>", "</table></div>")
    toc = []
    for h2 in md.toc_tokens[0]["children"] if md.toc_tokens else []:
        toc.append({"id": h2["id"], "title": html.unescape(h2["name"]), "level": 2})
        toc += [{"id": h3["id"], "title": html.unescape(h3["name"]), "level": 3} for h3 in h2["children"]]
    OUT.parent.mkdir(exist_ok=True)
    OUT.write_text(
        "// Generated by scripts/build-docs.py from docs/README.md. Edit that file and run the script again.\n"
        f"export const DOCS_TOC: {{ id: string; title: string; level: number }}[] = {json.dumps(toc, ensure_ascii=False)};\n"
        f"export const DOCS_DIAGRAMS = {len(svgs)};\n"
        f"export const DOCS_HTML = {json.dumps(body, ensure_ascii=False)};\n")
    print(f"{len(svgs)} diagrams, {len(toc)} headings -> {OUT.relative_to(ROOT)} ({OUT.stat().st_size // 1024} KiB)")


if __name__ == "__main__":
    build()
