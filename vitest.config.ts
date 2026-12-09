import { defineConfig } from "vitest/config";

export default defineConfig({
  test: { include: ["clients/**/test/**/*.test.ts", "workers/test/**/*.test.ts", "app/**/*.test.ts"] },
});
