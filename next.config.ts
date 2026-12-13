import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  // Cold sector previews can exceed the default 30s rewrite timeout.
  experimental: { cpus: 2, proxyTimeout: 210_000 },
  // Browser requests stay same-origin, including Privy-authorized POSTs.
  async rewrites() {
    const api = process.env.NEXT_PUBLIC_API_URL?.replace(/\/$/, "");
    return api ? ["preview", "relay", "index/:id"].map((path) => ({
      source: `/api/${path}`, destination: `${api}/api/${path}`,
    })) : [];
  },
  // The client and the Worker import TypeScript with `.js` extensions, as
  // tsc and Node want for the scripts; webpack maps those back to the `.ts`
  // files (Turbopack does not, so the build runs with --webpack).
  webpack: (config) => {
    config.resolve.extensionAlias = { ".js": [".ts", ".tsx", ".js"] };
    return config;
  },
};

export default nextConfig;
