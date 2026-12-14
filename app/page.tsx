import { Attribution } from "./components/attribution";
import { ClientData } from "./components/client-data";
import { Overview } from "./components/overview";
import { CLIENT, index, indices, thinnest } from "./lib/api";

export default async function Home() {
  if (CLIENT) return <ClientData />;
  const rows = await indices();
  // Keep the comparison bounded even as more indices are published.
  const views = await Promise.all(thinnest(rows).map((row) => index(row.id)));
  return <><Overview rows={rows} views={views} />{!rows.length && <Attribution />}</>;
}
