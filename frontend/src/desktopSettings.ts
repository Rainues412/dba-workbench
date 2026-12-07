import { useQuery } from "@tanstack/react-query";
import { api, jsonBody } from "./api/client";

export type DesktopSettings = {
  auto_start: boolean;
  silent_start: boolean;
  close_to_tray: boolean;
  startup_conflict: boolean;
  native_window: boolean;
  revision: number;
  supports_browser_mode?: boolean;
  browser_enabled?: boolean;
  browser_path?: string;
  browser_component_ready?: boolean;
  browser_component_removable?: boolean;
  browser_running?: boolean;
  browser_url?: string | null;
  browser_error?: string | null;
};
export type BrowserChoice = { name: string; path: string };
export type DesktopChanges = Partial<Pick<DesktopSettings, "auto_start" | "silent_start" | "close_to_tray" | "browser_enabled" | "browser_path">>;

export const desktopSettingsApi = {
  read: (signal: AbortSignal) => api<DesktopSettings>("/api/desktop/settings", { signal }),
  update: (changes: DesktopChanges, revision: number) =>
    api<DesktopSettings>("/api/desktop/settings", { method: "PUT", body: jsonBody(changes), revision }),
  browsers: () => api<BrowserChoice[]>("/api/desktop/browsers"),
  pickBrowser: () => api<BrowserChoice | null>("/api/desktop/browsers/pick", { method: "POST" }),
  openBrowser: () => api<void>("/api/desktop/browser/open", { method: "POST" }),
  removeComponent: () => api<DesktopSettings>("/api/desktop/browser-component", { method: "DELETE" }),
};

export function useDesktopSettings(enabled: boolean) {
  return useQuery({ queryKey: ["desktop", "settings"], queryFn: ({ signal }) => desktopSettingsApi.read(signal), enabled, refetchOnWindowFocus: "always" });
}
