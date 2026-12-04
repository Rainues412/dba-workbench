import { useState } from "react";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { afterEach, expect, it, vi } from "vitest";
import { WorkbenchSettings } from "../components/WorkbenchSettings";

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });
function harness(options: { failSave?: boolean; available?: boolean; secret?: boolean; conflictSave?: boolean } = {}) {
  let settings = { windows_enabled: false, dingtalk_enabled: false, notify_time: "09:30", client_id: "test-client", robot_code: "test-robot", user_id: "self-user", secret_set: options.secret ?? false, revision: 1, worker_available: options.available ?? true };
  let rows: unknown[] = [];
  let conflictSave = options.conflictSave;
  const fetcher = vi.fn(async (path: string, init?: RequestInit) => {
    if (path === "/api/notifications/settings") {
      if (init?.method === "PUT") {
        if (conflictSave) {
          conflictSave = false;
          settings = { ...settings, notify_time: "11:00", revision: settings.revision + 1 };
          return Response.json({ detail: "配置已更新" }, { status: 409 });
        }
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
  function Dialog() { const [open, setOpen] = useState(true); return open ? <WorkbenchSettings desktop onClose={() => setOpen(false)} /> : <button onClick={() => setOpen(true)}>重新打开</button>; }
  render(<QueryClientProvider client={client}><MemoryRouter><Dialog /></MemoryRouter></QueryClientProvider>);
  fireEvent.click(screen.getByRole("button", { name: "通知" }));
  return fetcher;
}
it("shows the approved daily policy and defaults to 09:30", async () => {
  harness();
  expect(await screen.findByLabelText("每天提醒时间")).toHaveValue("09:30");
  expect(screen.getByText(/截止前一天、当天及逾期每天提醒/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "测试 Windows 通知" })).toBeDisabled();
});
it("autosaves preferences without saving or discarding the DingTalk draft", async () => {
  const fetcher = harness();
  fireEvent.change(await screen.findByLabelText("Client Secret"), { target: { value: "test-only-secret" } });
  fireEvent.click(screen.getByRole("switch", { name: "Windows 通知" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "测试 Windows 通知" })).toBeEnabled());
  expect(screen.getByLabelText("Client Secret")).toHaveValue("test-only-secret");
  expect(screen.queryByRole("button", { name: "重新读取" })).not.toBeInTheDocument();
  const first = fetcher.mock.calls.find(([, init]) => init?.method === "PUT")!;
  expect(JSON.parse(String(first[1]?.body))).toEqual({ windows_enabled: true });
  fireEvent.change(screen.getByLabelText("每天提醒时间"), { target: { value: "10:15" } });
  fireEvent.blur(screen.getByLabelText("每天提醒时间"));
  await waitFor(() => expect(screen.getByRole("button", { name: "保存钉钉配置" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "保存钉钉配置" }));
  await waitFor(() => expect(screen.getByLabelText("Client Secret")).toHaveValue(""));
  const puts=fetcher.mock.calls.filter(([, init]) => init?.method === "PUT");
  expect(JSON.parse(String(puts[1][1]?.body))).toEqual({ notify_time: "10:15" });
  const body=JSON.parse(String(puts[2][1]?.body));
  expect(body).toMatchObject({ client_secret: "test-only-secret" });
  expect(body).not.toHaveProperty("windows_enabled"); expect(body).not.toHaveProperty("notify_time");
  expect(new Headers(puts[2][1]?.headers).get("If-Match")).toBe("3");
  expect(screen.getByRole("button", { name: "保存钉钉配置" }).closest("section")).toHaveAttribute("aria-label", "钉钉通知设置");
});
it("discards unsaved DingTalk inputs on closing but retains the autosaved Windows switch", async () => {
  harness();
  fireEvent.change(await screen.findByLabelText("Client ID"), { target: { value: "unsaved-client" } });
  fireEvent.click(screen.getByRole("switch", { name: "Windows 通知" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "测试 Windows 通知" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "完成" }));
  fireEvent.click(screen.getByRole("button", { name: "重新打开" }));
  fireEvent.click(screen.getByRole("button", { name: "通知" }));
  expect(await screen.findByLabelText("Client ID")).toHaveValue("test-client");
  expect(screen.getByRole("switch", { name: "Windows 通知" })).toBeChecked();
});
it("retains unsaved credentials after failure and does not claim delivery while queued", async () => {
  harness({ failSave: true });
  fireEvent.change(await screen.findByLabelText("Client Secret"), { target: { value: "test-only-secret" } });
  fireEvent.click(screen.getByRole("button", { name: "保存钉钉配置" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("模拟保存失败");
  expect(screen.getByLabelText("Client Secret")).toHaveValue("test-only-secret");
});
it("queues a saved channel test and shows waiting until the worker reports a result", async () => {
  const fetcher = harness();
  fireEvent.click(await screen.findByRole("switch", { name: "Windows 通知" }));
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

it("keeps failed autosaves retryable without enabling Windows or clearing the DingTalk draft", async () => {
  harness({ failSave: true });
  fireEvent.change(await screen.findByLabelText("Client ID"), { target: { value: "unsaved-client" } });
  fireEvent.click(screen.getByRole("switch", { name: "Windows 通知" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("模拟保存失败");
  expect(screen.getByRole("switch", { name: "Windows 通知" })).not.toBeChecked();
  expect(screen.getByRole("button", { name: "测试 Windows 通知" })).toBeDisabled();
  expect(screen.getByLabelText("Client ID")).toHaveValue("unsaved-client");
});
it("refreshes a conflicting preference revision while preserving the DingTalk draft for retry", async () => {
  const fetcher = harness({ conflictSave: true });
  fireEvent.change(await screen.findByLabelText("Client Secret"), { target: { value: "test-only-secret" } });
  fireEvent.change(screen.getByLabelText("每天提醒时间"), { target: { value: "10:15" } });
  fireEvent.blur(screen.getByLabelText("每天提醒时间"));
  expect(await screen.findByRole("alert")).toHaveTextContent("钉钉输入已保留");
  expect(screen.getByLabelText("每天提醒时间")).toHaveValue("11:00");
  expect(screen.getByLabelText("Client Secret")).toHaveValue("test-only-secret");
  fireEvent.click(screen.getByRole("button", { name: "保存钉钉配置" }));
  await waitFor(() => expect(screen.getByLabelText("Client Secret")).toHaveValue(""));
  const puts = fetcher.mock.calls.filter(([, init]) => init?.method === "PUT");
  expect(new Headers(puts[1][1]?.headers).get("If-Match")).toBe("2");
});
