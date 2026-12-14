/** Which build this is. Both are read at build time. */

/** The hosted build: every page is a static shell and the browser loads its data from same-origin `/api`. */
export const CLIENT = process.env.NEXT_PUBLIC_CLIENT_DATA === "1";
/** The local fixture demo: invented tokens, no chain. */
export const DEMO = process.env.NEXT_PUBLIC_DEMO === "1";
/** Whether a visitor can publish from this build: it knows the program, Solana and the relayer that pays. Otherwise /create previews. */
export const PUBLISHES = !DEMO && !!process.env.NEXT_PUBLIC_RELAYER && !!process.env.NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID && !!process.env.NEXT_PUBLIC_L1_RPC_URL;
