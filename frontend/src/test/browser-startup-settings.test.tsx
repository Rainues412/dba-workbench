import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider, focusManager } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { afterEach, expect, it, vi } from "vitest";
import { WorkbenchSettings } from "../components/WorkbenchSettings";
import type { DesktopSettings } from "../desktopSettings";
import { listenForAppFocus } from "../api/focusRefresh";

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });
function harness(overrides: Partial<DesktopSettings> = {}, update?: (changes: Record<string, unknown>) => Promise<Response>, browserRequest?: (path: string) => Promise<Response>) {
  let settings: DesktopSettings = { auto_start: false, silent_start: false, close_to_tray: true, native_window: true,
    startup_conflict: false, revision: 9, supports_browser_mode: true, browser_enabled: false, browser_path: "", browser_component_ready: false, browser_running: false, ...overrides };
  const fetcher = vi.fn(async (path: string, init?: RequestInit) => {
    if (path === "/api/desktop/browsers") return Response.json([{ name: "系统默认浏览器", path: "" }, { name: "测试浏览器", path: "D:\\Browser\\browser.exe" }]);
    if (browserRequest && ["/api/desktop/browsers/pick", "/api/desktop/browser/open"].includes(path)) return browserRequest(path);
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

it("refreshes an externally disabled startup setting on return and reenables it with the current revision", async () => {
  focusManager.setEventListener(listenForAppFocus);
  try {
    const fetcher = harness({ auto_start: true });
    const toggle = await screen.findByRole("switch", { name: "开机自启" });
    expect(toggle).toBeChecked();
    let external: DesktopSettings = { auto_start: false, silent_start: false, close_to_tray: true, native_window: true, startup_conflict: false, revision: 10 };
    const original = fetcher.getMockImplementation()!;
    fetcher.mockImplementation(async (path, init) => {
      if (path === "/api/desktop/settings") {
        if (init?.method === "PUT") external = { ...external, ...JSON.parse(String(init.body)), revision: external.revision + 1 };
        return Response.json(external);
      }
      return original(path, init);
    });
    window.dispatchEvent(new Event("focus"));
    await waitFor(() => expect(toggle).not.toBeChecked());
    await waitFor(() => expect(toggle).toBeEnabled());
    fireEvent.click(toggle);
    await waitFor(() => expect(toggle).toBeChecked());
    const put = fetcher.mock.calls.find(([, init]) => init?.method === "PUT")!;
    expect(new Headers(put[1]?.headers).get("If-Match")).toBe("10");
  } finally { focusManager.setEventListener(() => () => {}); }
});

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

it("chooses a custom browser from the same menu and saves the selected executable", async () => {
  const fetcher = harness({ browser_enabled: true }, undefined, async () => Response.json({ name: "自选浏览器", path: "D:\\Custom\\browser.exe" }));
  const select = await screen.findByRole("combobox", { name: "打开工作台的浏览器" });
  fireEvent.change(select, { target: { value: "__pick_browser__" } });
  await waitFor(() => expect(select).toHaveValue("D:\\Custom\\browser.exe"));
  expect(screen.getByRole("option", { name: "自选浏览器" })).toBeInTheDocument();
  const put = fetcher.mock.calls.find(([, init]) => init?.method === "PUT")!;
  expect(JSON.parse(String(put[1]!.body))).toEqual({ browser_path: "D:\\Custom\\browser.exe" });
});

it("keeps the saved browser when the custom executable picker is cancelled", async () => {
  const fetcher = harness({ browser_enabled: true, browser_path: "D:\\Browser\\browser.exe" }, undefined, async () => Response.json(null));
  const select = await screen.findByRole("combobox", { name: "打开工作台的浏览器" });
  await screen.findByRole("option", { name: "测试浏览器" });
  fireEvent.change(select, { target: { value: "__pick_browser__" } });
  await waitFor(() => expect(select).toBeEnabled());
  expect(select).toHaveValue("D:\\Browser\\browser.exe");
  expect(fetcher.mock.calls.some(([, init]) => init?.method === "PUT")).toBe(false);
  expect(screen.getByRole("button", { name: "打开工作台" })).toBeEnabled();
});

it("shows opening progress, prevents duplicate requests and lets a failed launch be retried", async () => {
  let finish!: (response: Response) => void;
  let launches = 0;
  harness({ browser_enabled: true }, undefined, async () => {
    launches += 1;
    return launches === 1 ? new Promise((resolve) => { finish = resolve; }) : Response.json(null);
  });
  fireEvent.click(await screen.findByRole("button", { name: "打开工作台" }));
  const pending = await screen.findByRole("button", { name: "正在打开…" });
  expect(pending).toBeDisabled();
  expect(pending).toHaveAttribute("aria-busy", "true");
  fireEvent.click(pending);
  expect(launches).toBe(1);
  finish(Response.json({ detail: "浏览器启动失败，请重试。" }, { status: 503 }));
  await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("浏览器启动失败，请重试。"));
  fireEvent.click(screen.getByRole("button", { name: "打开工作台" }));
  await waitFor(() => expect(launches).toBe(2));
  await waitFor(() => expect(screen.getByRole("button", { name: "打开工作台" })).toBeEnabled());
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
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

it("shows ordinary preference success above the footer and clears it automatically", async () => {
  harness();
  fireEvent.click(screen.getByRole("button", { name: "外观与阅读" }));
  fireEvent.change(screen.getByRole("combobox", { name: "界面密度" }), { target: { value: "comfortable" } });
  const result = await screen.findByText("已保存");
  expect(result).toHaveClass("settings-toast");
  expect(result.closest("footer")).toBeNull();
  await waitFor(() => expect(screen.queryByText("已保存")).not.toBeInTheDocument(), { timeout: 2400 });
});

it("keeps startup save failures beside the initiating row and leaves the control available for retry", async () => {
  harness({}, async () => Response.json({ detail: "启动设置写入失败" }, { status: 503 }));
  const toggle = await screen.findByRole("switch", { name: "开机自启" });
  fireEvent.click(toggle);
  const error = await screen.findByRole("alert");
  expect(error).toHaveTextContent("启动设置写入失败");
  expect(error.closest(".settings-operation")).toContainElement(toggle);
  await waitFor(() => expect(toggle).toBeEnabled());
  expect(toggle).not.toBeChecked();
});

it.each(["开机自启", "静默启动", "关闭时最小化到托盘", "浏览器访问"])("keeps %s content stable while its switch saves", async (name) => {
  let finish!: (response: Response) => void;
  harness({}, () => new Promise((resolve) => { finish = resolve; }));
  const toggle = await screen.findByRole("switch", { name });
  const row = toggle.closest(".preference-row")!;
  const description = row.textContent;
  const details = row.querySelectorAll("small").length;
  fireEvent.click(toggle);
  await waitFor(() => expect(toggle).toHaveAttribute("aria-busy", "true"));
  expect(toggle).toBeDisabled();
  expect(row.textContent).toBe(description);
  expect(row.querySelectorAll("small")).toHaveLength(details);
  expect(screen.queryByText("正在保存…")).not.toBeInTheDocument();
  finish(Response.json({ auto_start: false, silent_start: false, close_to_tray: true, native_window: true, startup_conflict: false, revision: 10, supports_browser_mode: true, browser_enabled: false, browser_component_ready: false }));
  await waitFor(() => expect(toggle).not.toHaveAttribute("aria-busy"));
});
