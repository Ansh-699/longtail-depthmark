import { Attribution } from "../../components/attribution";
import { Market } from "../../components/market";
import { Sector } from "../../components/sector";
import { DEMO, MARKET, idOf, index, note } from "../../lib/api";

export default async function IndexPage({ params }: { params: Promise<{ slug: string }> }) {
  if (MARKET) return <Market />;
  const id = idOf((await params).slug);
  const view = id === null ? null : await index(id);
  if (!view || id === null) return <><p>Index unavailable. <a href="/">Browse all indices</a></p><Attribution /></>;
  return <Sector view={view} weekly={DEMO ? null : await note(id)} />;
}
