/**
 * Privy access tokens are ES256 JWTs signed with the app's key. This
 * verifies one with WebCrypto and nothing else: signature, issuer,
 * audience and expiry.
 *
 * Not checked against a real Privy token in this round: the test signs
 * its own with a key it generates.
 */

const decode = (part: string) => Uint8Array.from(atob(part.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
const json = (part: string) => JSON.parse(new TextDecoder().decode(decode(part)));

/** The app's verification key from the Privy dashboard: an SPKI public key in PEM. */
export function importVerificationKey(pem: string): Promise<CryptoKey> {
  const der = decode(pem.replace(/-----[A-Z ]+-----/g, "").replace(/\s+/g, ""));
  return crypto.subtle.importKey("spki", der, { name: "ECDSA", namedCurve: "P-256" }, false, ["verify"]);
}

/** The user id (`sub`) of a valid token for `appId`; throws with the reason otherwise. */
export async function verifyPrivyToken(token: string, key: CryptoKey, appId: string, now = Math.floor(Date.now() / 1000)): Promise<string> {
  const parts = token.split(".");
  if (parts.length !== 3) throw new Error("not a token");
  let header, claims, signature;
  try {
    [header, claims, signature] = [json(parts[0]), json(parts[1]), decode(parts[2])];
  } catch {
    throw new Error("not a token");
  }
  if (header.alg !== "ES256") throw new Error("wrong algorithm");
  const signed = new TextEncoder().encode(`${parts[0]}.${parts[1]}`);
  if (!(await crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, key, signature, signed))) throw new Error("bad signature");
  if (claims.iss !== "privy.io") throw new Error("wrong issuer");
  const audience = Array.isArray(claims.aud) ? claims.aud : [claims.aud];
  if (!audience.includes(appId)) throw new Error("wrong audience");
  if (typeof claims.exp !== "number" || claims.exp <= now) throw new Error("expired");
  if (typeof claims.sub !== "string" || claims.sub === "") throw new Error("no subject");
  return claims.sub;
}
