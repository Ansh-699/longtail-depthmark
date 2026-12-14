import { Attribution } from "../../components/attribution";
import { ClientData } from "../../components/client-data";
import { Sector } from "../../components/sector";
import { CLIENT, DEMO, idOf, index, note } from "../../lib/api";

export default async function IndexPage({ params }: { params: Promise<{ slug: string }> }) {
  if (CLIENT) return <ClientData />;
  const id = idOf((await params).slug);
  const view = id === null ? null : await index(id);
  if (!view || id === null) return <><p>Index unavailable. <a href="/">Browse all indices</a></p><Attribution /></>;
  return <Sector view={view} weekly={DEMO ? null : await note(id)} />;
}
