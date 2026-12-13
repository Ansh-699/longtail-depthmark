import { Attribution } from "../../components/attribution";
import { Market } from "../../components/market";
import { TokenDetail } from "../../components/token-detail";
import { MARKET, token } from "../../lib/api";

export default async function TokenPage({ params, searchParams }: {
  params: Promise<{ mint: string }>;
  searchParams: Promise<{ index?: string | string[] }>;
}) {
  if (MARKET) return <Market />;
  const { mint } = await params;
  const context = (await searchParams).index;
  const found = Array.isArray(context) ? null : await token(mint, context);
  if (!found) return <><p>Token unavailable for this index. <a href="/">Browse all indices</a></p><Attribution /></>;
  return <TokenDetail found={found} />;
}
