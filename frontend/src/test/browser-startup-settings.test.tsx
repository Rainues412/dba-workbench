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
    if (path === "/api/desktop/browser-component" && init?.method === "DELETE") {
      settings = { ...settings, browser_component_ready: false, browser_component_removable: false };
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
  expect(await screen.findByRole("switch", { name: "浏览器访问" })).not.toBeChecked();
  expect(screen.queryByRole("combobox", { name: "打开工作台的浏览器" })).not.toBeInTheDocument();
  expect(screen.getByRole("region", { name: "浏览器访问设置" })).toHaveTextContent("首次开启需下载组件");
});

it("waits for installation and saving before enabling the browser startup preference", async () => {
  let finish!: (response: Response) => void;
  const fetcher = harness({}, () => new Promise((resolve) => { finish = resolve; }));
  const toggle = await screen.findByRole("switch", { name: "浏览器访问" });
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
  const toggle = await screen.findByRole("switch", { name: "浏览器访问" });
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
  const remove = await screen.findByRole("button", { name: "移除浏览器服务组件" });
  expect(remove).toBeDisabled();
  expect(remove).toHaveAttribute("aria-description", "退出并重新打开工作台后可移除组件。");
});

it("keeps removal discoverable without deleting a reused source environment", async () => {
  harness({ browser_component_ready: true, browser_component_removable: false });
  const remove = await screen.findByRole("button", { name: "移除浏览器服务组件" });
  expect(remove).toBeVisible();
  expect(remove).toBeDisabled();
  expect(remove).toHaveAttribute("aria-description", "当前使用共用环境，无独立组件可移除。");
  expect(screen.queryByText("首次开启需下载组件。")).not.toBeInTheDocument();
});

it("keeps removal visible while browser access is enabled", async () => {
  harness({ browser_enabled: true, browser_component_ready: true, browser_component_removable: true });
  const remove = await screen.findByRole("button", { name: "移除浏览器服务组件" });
  expect(remove).toBeVisible();
  expect(remove).toBeDisabled();
  expect(remove).toHaveAttribute("aria-description", "请先关闭浏览器访问。");
});

it("removes an installed inactive component and keeps the entry visible afterward", async () => {
  const fetcher = harness({ browser_component_ready: true, browser_component_removable: true });
  const remove = await screen.findByRole("button", { name: "移除浏览器服务组件" });
  expect(remove).toBeEnabled();
  fireEvent.click(remove);
  await waitFor(() => expect(fetcher.mock.calls.some(([path, init]) => path === "/api/desktop/browser-component" && init?.method === "DELETE")).toBe(true));
  await waitFor(() => expect(remove).toHaveAttribute("aria-description", "尚未安装独立组件。"));
  expect(remove).toBeVisible();
  expect(remove).toBeDisabled();
});
