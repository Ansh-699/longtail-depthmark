/**
 * The embed. A route handler rather than a page, so that nothing but the
 * markup of `lib/embed.ts` is sent: no script at all.
 */
import { index } from "../../lib/api";
import { embedHtml } from "../../lib/embed";

export async function GET(request: Request, { params }: { params: Promise<{ id: string }> }): Promise<Response> {
  const id = Number((await params).id);
  const view = Number.isInteger(id) && id > 0 ? await index(id) : null;
  if (!view) return new Response("No such index.", { status: 404 });
  return new Response(embedHtml(view, new URL(request.url).origin), { headers: { "content-type": "text/html; charset=utf-8", "cache-control": "public, max-age=30" } });
}
