import config from "./markets.json";
import {market,index,preview} from "./feed.mjs";
import {embedHtml} from "../../app/lib/embed.ts";

const policy = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; object-src 'none'; base-uri 'none'; form-action 'self'";
const headers={"Cache-Control":"no-store, no-transform","X-Content-Type-Options":"nosniff","Referrer-Policy":"no-referrer"};
const json=(data,status=200)=>Response.json(data,{status,headers});
const fail=(status,error)=>json({error},status);
const lookup=id=>config.sectors.find(s=>String(s.id)===id);

async function compose(request,env) {
  const from=request.headers.get("origin");
  if(from && from!==new URL(request.url).origin)return fail(403,"Use the preview on this site.");
  if(request.headers.get("content-type")?.split(";")[0].trim().toLowerCase()!=="application/json")return fail(415,"Send a JSON rule.");
  if(!request.body)return fail(400,"Missing rule.");
  const input=new Uint8Array(16384);
  let size=0;
  for await(const part of request.body){
    if(size+part.length>input.length)return fail(413,"Rule too large.");
    input.set(part,size);
    size+=part.length;
  }
  function parse(value) {
    const rule=typeof value==="string"?value:JSON.stringify(value);
    const categories=JSON.parse(rule)?.universe?.categories;
    const sector=Array.isArray(categories) && categories.length===1 && config.sectors.find(s=>s.category===categories[0]);
    if(!sector || new TextEncoder().encode(rule).length>510)throw Error("Unsupported rule");
    return [sector,rule];
  }
  let current, pinned;
  try {
    const body=JSON.parse(new TextDecoder().decode(input.subarray(0,size)));
    current=parse(body.rule);
    if(body.pinned!==undefined)pinned=parse(body.pinned);
  } catch {return fail(422,"Choose one supported sector and a rule within 510 bytes.");}
  const feed=await market(env);
  const result=preview(feed,...current);
  if(result.error)return json(result,422);
  // Even across a cache refresh both portfolios must use exactly the same prices and reserves.
  if(pinned){
    result.baseline=preview(feed,...pinned);
    if(result.baseline.error)return json(result.baseline,422);
  }
  return json(result);
}

async function read(path,url,env) {
  if(path==="/api/indices"){
    const feed=await market(env);
    const results=config.sectors.map(s=>index(feed,s));
    return json({asOf:feed.asOf,indices:results.map(x=>x.summary),views:results.map(x=>x.view)});
  }
  const match=/^\/(api\/index|embed)\/([123])(?:\/(history|week))?$/.exec(path);
  if(match){
    const {view,summary}=index(await market(env),lookup(match[2]));
    if(match[1]==="embed"){
      if(match[3])return fail(404,"Unknown chart.");
      return new Response(embedHtml(view,""),{headers:{...headers,"Content-Type":"text/html; charset=utf-8","Content-Security-Policy":policy}});
    }
    if(match[3]==="history")return json({history:view.history});
    if(match[3]==="week")return json({change7d:summary.change7d});
    return json({index:view,asOf:view.snapshot.asOf});
  }
  if(path.startsWith("/api/token/")){
    const mint=path.slice(11), ids=url.searchParams.getAll("index");
    const sector=config.sectors.find(s=>Object.values(s.coins).includes(mint));
    if(!sector||ids.length>1||(ids.length===1&&ids[0]!==String(sector.id)))return fail(404,"Token outside this index.");
    const {view}=index(await market(env),sector);
    const {tokens,impactBps,asOf}=view.snapshot;
    const token=tokens.find(t=>t.mint===mint);
    return token?json({token,impactBps,asOf,indexId:view.id,indexName:view.name}):fail(503,"No fresh quote for this mint.");
  }
  return fail(404,"Unknown resource.");
}

export default {
  async fetch(request,env){
    const url=new URL(request.url);
    let path;
    try {path=decodeURIComponent(url.pathname).replace(/\/$/,"")||"/";}
    catch {return fail(400,"Invalid path.");}
    try {
      if(path==="/api/preview" && request.method==="POST")return await compose(request,env);
      if(!["GET","HEAD"].includes(request.method))return fail(405,"Read only.");
      if(path.startsWith("/api/")||path.startsWith("/embed/"))return await read(path,url,env);
    } catch {return fail(503,"Market data is unavailable or stale. Please retry.");}
    if(path==="/favicon.ico")return new Response(null,{status:204});
    const asset=/^\/_next\/static\/[\w.\/\[\]-]+\.(js|css|woff2)$/.test(path)||path==="/icon.svg";
    const rsc=request.headers.get("RSC")==="1"||url.searchParams.has("_rsc");
    if(!asset){
      if(config.sectors.some(s=>path==="/i/"+s.id||path==="/i/"+s.category+"-"+s.id))path="/sector";
      else if(/^\/token\/[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(path))path="/token";
      else if(!["/","/create","/methodology"].includes(path))return fail(404,"Page unavailable.");
      path=(path==="/" ? "/index":path)+(rsc?".rsc":".html");
    }
    url.pathname=path.split("/").map(encodeURIComponent).join("/");
    url.search="";
    const file=await env.ASSETS.fetch(new Request(url,request));
    const out=new Headers(file.headers);
    out.set("Content-Security-Policy",policy+"; frame-ancestors 'none'");
    out.set("X-Content-Type-Options","nosniff");
    out.set("Referrer-Policy","no-referrer");
    if(!asset){
      out.set("Content-Type",(rsc?"text/x-component":"text/html")+"; charset=utf-8");
      out.set("Cache-Control","no-store, no-transform");
      out.append("Vary","RSC, Next-Router-State-Tree, Next-Router-Prefetch, Next-Router-Segment-Prefetch");
    }
    return new Response(file.body,{status:file.status,headers:out});
  }
};
