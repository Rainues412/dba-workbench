import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { afterEach, expect, it, vi } from "vitest";
import { WorkbenchSettings } from "../components/WorkbenchSettings";

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });
function harness(options: { failSave?: boolean; available?: boolean; secret?: boolean } = {}) {
  let settings = { windows_enabled: false, dingtalk_enabled: false, notify_time: "09:30", client_id: "test-client", robot_code: "test-robot", user_id: "self-user", secret_set: options.secret ?? false, revision: 1, worker_available: options.available ?? true };
  let rows: unknown[] = [];
  const fetcher = vi.fn(async (path: string, init?: RequestInit) => {
    if (path === "/api/notifications/settings") {
      if (init?.method === "PUT") {
        if (options.failSave) return Response.json({ detail: "模拟保存失败" }, { status: 503 });
        const changes = JSON.parse(String(init.body));
        settings = { ...settings, ...changes, secret_set: changes.clear_secret ? false : Boolean(changes.client_secret) || settings.secret_set, revision: settings.revision + 1 };
      }
      return Response.json(settings);
    }
    if (path === "/api/notifications/deliveries") return Response.json(rows);
    if (path === "/api/notifications/test") {
      const { channel } = JSON.parse(String(init?.body));
      rows = [{ id: 7, channel, title: "通知测试", state: "pending", attempts: 0, error: "" }];
      return Response.json({ id: 7, state: "pending" });
    }
    return Response.json({});
  });
  vi.stubGlobal("fetch", fetcher);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
  render(<QueryClientProvider client={client}><MemoryRouter><WorkbenchSettings desktop onClose={() => {}} /></MemoryRouter></QueryClientProvider>);
  fireEvent.click(screen.getByRole("button", { name: "通知" }));
  return fetcher;
}
it("shows the approved daily policy and defaults to 09:30", async () => {
  harness();
  expect(await screen.findByLabelText("每天提醒时间")).toHaveValue("09:30");
  expect(screen.getByText(/截止前一天、截止当天，以及逾期后的每天/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "测试 Windows 通知" })).toBeDisabled();
});
it("saves channels, custom time and local credentials with revision protection", async () => {
  const fetcher = harness();
  fireEvent.change(await screen.findByLabelText("每天提醒时间"), { target: { value: "10:15" } });
  fireEvent.click(screen.getByRole("switch", { name: "Windows 通知" }));
  fireEvent.change(screen.getByLabelText("Client Secret"), { target: { value: "test-only-secret" } });
  fireEvent.click(screen.getByRole("switch", { name: "钉钉单聊通知" }));
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  await waitFor(() => expect(screen.getByLabelText("Client Secret")).toHaveValue(""));
  expect(screen.getByLabelText("Client Secret")).toHaveAttribute("placeholder", "已保存，留空保留");
  const put = fetcher.mock.calls.find(([, init]) => init?.method === "PUT")!;
  expect(new Headers(put[1]?.headers).get("If-Match")).toBe("1");
  expect(JSON.parse(String(put[1]?.body))).toMatchObject({ notify_time: "10:15", windows_enabled: true, dingtalk_enabled: true, client_secret: "test-only-secret" });
});
it("retains unsaved credentials after failure and does not claim delivery while queued", async () => {
  harness({ failSave: true });
  fireEvent.change(await screen.findByLabelText("Client Secret"), { target: { value: "test-only-secret" } });
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("模拟保存失败");
  expect(screen.getByLabelText("Client Secret")).toHaveValue("test-only-secret");
});
it("queues a saved channel test and shows waiting until the worker reports a result", async () => {
  const fetcher = harness();
  fireEvent.click(await screen.findByRole("switch", { name: "Windows 通知" }));
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  const test = screen.getByRole("button", { name: "测试 Windows 通知" });
  await waitFor(() => expect(test).toBeEnabled()); fireEvent.click(test);
  expect(await screen.findByText("等待发送")).toBeInTheDocument();
  expect(screen.queryByText("已提交 Windows")).not.toBeInTheDocument();
  expect(fetcher.mock.calls.some(([path]) => path === "/api/notifications/test")).toBe(true);
});
it("keeps tests disabled when the native notification worker is unavailable", async () => {
  harness({ available: false });
  expect(await screen.findByRole("alert")).toHaveTextContent("通知后台未运行");
  expect(screen.getByRole("button", { name: "测试钉钉通知" })).toBeDisabled();
});
