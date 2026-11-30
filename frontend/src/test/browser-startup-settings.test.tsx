import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { afterEach, expect, it, vi } from "vitest";
import { WorkbenchSettings } from "../components/WorkbenchSettings";
import type { DesktopSettings } from "../desktopSettings";

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });
function harness(overrides: Partial<DesktopSettings> = {}, update?: (changes: Record<string, unknown>) => Promise<Response>) {
  let settings: DesktopSettings = { auto_start: false, silent_start: false, close_to_tray: true, native_window: true,
    startup_conflict: false, revision: 9, supports_browser_mode: true, browser_enabled: false, browser_path: "", browser_component_ready: false, browser_running: false, ...overrides };
  const fetcher = vi.fn(async (path: string, init?: RequestInit) => {
    if (path === "/api/desktop/browsers") return Response.json([{ name: "系统默认浏览器", path: "" }, { name: "测试浏览器", path: "D:\\Browser\\browser.exe" }]);
    if (path === "/api/desktop/settings") {
      if (init?.method === "PUT") {
        const changes = JSON.parse(String(init.body));
        if (update) return update(changes);
        settings = { ...settings, ...changes, revision: settings.revision + 1 };
      }
      return Response.json(settings);
    }
    return Response.json({});
  });
  vi.stubGlobal("fetch", fetcher);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
  render(<QueryClientProvider client={client}><MemoryRouter><WorkbenchSettings desktop onClose={() => {}} /></MemoryRouter></QueryClientProvider>);
  fireEvent.click(screen.getByRole("button", { name: "窗口与启动" }));
  return fetcher;
}

it("places browser access under window and startup and defaults it to off", async () => {
  harness();
  expect(await screen.findByRole("switch", { name: "独立浏览器访问" })).not.toBeChecked();
  expect(screen.queryByRole("combobox", { name: "打开工作台的浏览器" })).not.toBeInTheDocument();
  expect(screen.getByRole("region", { name: "独立浏览器访问设置" })).toHaveTextContent("首次开启需下载组件");
});

it("waits for installation and saving before enabling the browser startup preference", async () => {
  let finish!: (response: Response) => void;
  const fetcher = harness({}, () => new Promise((resolve) => { finish = resolve; }));
  const toggle = await screen.findByRole("switch", { name: "独立浏览器访问" });
  fireEvent.click(toggle);
  await waitFor(() => expect(toggle).toBeDisabled());
  expect(toggle).not.toBeChecked();
  finish(Response.json({ auto_start: false, silent_start: false, close_to_tray: true, native_window: true, startup_conflict: false,
    revision: 10, supports_browser_mode: true, browser_enabled: true, browser_path: "", browser_component_ready: true }));
  await waitFor(() => expect(toggle).toBeChecked());
  expect(screen.getByRole("combobox", { name: "打开工作台的浏览器" })).toBeVisible();
  const put = fetcher.mock.calls.find(([, init]) => init?.method === "PUT")!;
  expect(JSON.parse(String(put[1]!.body))).toEqual({ browser_enabled: true });
  expect(new Headers(put[1]!.headers).get("If-Match")).toBe("9");
});

it("keeps Tauri startup selected when the component download fails", async () => {
  harness({}, async () => Response.json({ detail: "组件下载失败" }, { status: 503 }));
  const toggle = await screen.findByRole("switch", { name: "独立浏览器访问" });
  fireEvent.click(toggle);
  await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("组件下载失败"));
  expect(toggle).not.toBeChecked();
});

it("saves the selected browser separately from startup and silent options", async () => {
  const fetcher = harness({ browser_enabled: true, silent_start: true });
  const select = await screen.findByRole("combobox", { name: "打开工作台的浏览器" });
  await screen.findByRole("option", { name: "测试浏览器" });
  fireEvent.change(select, { target: { value: "D:\\Browser\\browser.exe" } });
  await waitFor(() => expect(select).toHaveValue("D:\\Browser\\browser.exe"));
  const put = fetcher.mock.calls.find(([, init]) => init?.method === "PUT")!;
  expect(JSON.parse(String(put[1]!.body))).toEqual({ browser_path: "D:\\Browser\\browser.exe" });
  expect(screen.getByRole("switch", { name: "静默启动" })).toBeChecked();
});

it("does not remove a browser component that is still serving the current session", async () => {
  harness({ browser_component_ready: true, browser_running: true });
  expect(await screen.findByRole("button", { name: "移除浏览器服务组件" })).toBeDisabled();
  expect(screen.getByText("退出后重新打开，即可移除组件。")).toBeVisible();
});

it("does not offer to remove a reused source environment", async () => {
  harness({ browser_component_ready: true, browser_component_removable: false });
  await screen.findByRole("switch", { name: "独立浏览器访问" });
  expect(screen.queryByRole("button", { name: "移除浏览器服务组件" })).not.toBeInTheDocument();
  expect(screen.queryByText("首次开启需下载组件。")).not.toBeInTheDocument();
});
