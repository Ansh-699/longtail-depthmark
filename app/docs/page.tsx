import { DOCS_HTML, DOCS_TOC } from "./content";

export const metadata = {
  title: "Docs | Depthmark",
  description: "How Depthmark works end to end: the site, the Worker, the service, CoinGecko data, Solana devnet and the MagicBlock rollup.",
};

/** The docs hub, `docs/README.md`, as HTML with its diagrams pre-rendered: `scripts/build-docs.py` writes `./content.ts`. */
export default function Docs() {
  const contents = (
    <ol>
      {DOCS_TOC.map((entry) => (
        <li key={entry.id} className={entry.level === 3 ? "sub" : undefined}>
          <a href={`#${entry.id}`}>{entry.title}</a>
        </li>
      ))}
    </ol>
  );
  return (
    <div className="docs">
      <aside className="docs-aside">
        <nav className="toc" aria-label="On this page">
          <p className="eyebrow">On this page</p>
          {contents}
        </nav>
      </aside>
      <div className="docs-main">
        <details className="docs-toc-small">
          <summary>On this page</summary>
          {contents}
        </details>
        <article className="docs-body" dangerouslySetInnerHTML={{ __html: DOCS_HTML }} />
      </div>
    </div>
  );
}
