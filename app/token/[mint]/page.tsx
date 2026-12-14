import { Attribution } from "../../components/attribution";
import { ClientData } from "../../components/client-data";
import { TokenDetail } from "../../components/token-detail";
import { CLIENT, token } from "../../lib/api";

export default async function TokenPage({ params, searchParams }: {
  params: Promise<{ mint: string }>;
  searchParams: Promise<{ index?: string | string[] }>;
}) {
  if (CLIENT) return <ClientData />;
  const { mint } = await params;
  const context = (await searchParams).index;
  const found = Array.isArray(context) ? null : await token(mint, context);
  if (!found) return <><p>Token unavailable for this index. <a href="/">Browse all indices</a></p><Attribution /></>;
  return <TokenDetail found={found} />;
}
