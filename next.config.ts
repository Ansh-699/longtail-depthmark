import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  // The client and the Worker import TypeScript with `.js` extensions, as
  // tsc and Node want for the scripts; webpack maps those back to the `.ts`
  // files (Turbopack does not, so the build runs with --webpack).
  webpack: (config) => {
    config.resolve.extensionAlias = { ".js": [".ts", ".tsx", ".js"] };
    return config;
  },
};

export default nextConfig;
