import { defineConfig } from "@playwright/test";

const executablePath = process.env.DBA_TEST_BROWSER;

export default defineConfig({
  testDir: "./e2e",
  workers: 1,
  use: {
    channel: executablePath ? undefined : "msedge",
    launchOptions: { executablePath },
    viewport: { width: 1440, height: 960 },
    reducedMotion: "reduce",
    locale: "zh-CN",
  },
});
