import { useState } from "react";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { afterEach, expect, it, vi } from "vitest";
import { WorkbenchSettings } from "../components/WorkbenchSettings";

afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.unstubAllEnvs(); });
type HistoryRow = { id: number; channel: string; title: string; state: string; attempts: number; draft_test: number; error: string; updated_at?: string };
function harness(options: { failSave?: boolean; failPreference?: boolean; available?: boolean; enabled?: boolean; empty?: boolean; secret?: boolean; conflictSave?: boolean; conflictPreference?: boolean; timeSaveWait?: Promise<void>; testState?: "pending" | "sent" | "failed"; rows?: HistoryRow[]; failLookup?: boolean; phone?: string; failReveal?: boolean } = {}) {
  let settings = { phone: options.phone ?? "", phone_unavailable: false, windows_enabled: false, dingtalk_enabled: options.enabled ?? false, notify_time: "09:30", client_id: options.empty ? "" : "test-client", robot_code: options.empty ? "" : "test-robot", user_id: options.empty ? "" : "self-user", secret_set: options.secret ?? false, revision: 1, worker_available: options.available ?? true };
  const rows: HistoryRow[] = options.rows ?? [];
  let conflictSave = options.conflictSave;
  let conflictPreference = options.conflictPreference;
  let nextId = 7;
  const recipients = new Map<number, string>();
  const phones = new Map<number, string>();
  const fetcher = vi.fn(async (path: string, init?: RequestInit) => {
    if (path === "/api/notifications/settings/reveal-secret") return options.failReveal
      ? Response.json({ detail: "Client Secret 无法解密，请重新填写。" }, { status: 422 })
      : Response.json({ client_secret: "saved-only-secret" });
    if (path === "/api/notifications/settings") {
      if (init?.method === "PUT") {
        const patch = JSON.parse(String(init.body));
        const credentialSave = "client_id" in patch || "client_secret" in patch || "robot_code" in patch || "user_id" in patch;
        if ("notify_time" in patch && options.timeSaveWait) await options.timeSaveWait;
        if (conflictPreference && !credentialSave) {
          conflictPreference = false;
          settings = { ...settings, notify_time: "11:00", revision: settings.revision + 1 };
          return Response.json({ detail: "配置已更新" }, { status: 409 });
        }
        if (conflictSave && credentialSave) {
          conflictSave = false;
          settings = { ...settings, notify_time: "11:00", revision: settings.revision + 1 };
          return Response.json({ detail: "配置已更新" }, { status: 409 });
        }
        if ((options.failSave && credentialSave) || (options.failPreference && !credentialSave)) return Response.json({ detail: "模拟保存失败" }, { status: 503 });
        const { client_secret, test_delivery_id, ...changes } = JSON.parse(String(init.body));
        settings = { ...settings, ...changes, user_id: recipients.get(test_delivery_id) ?? settings.user_id, phone: phones.get(test_delivery_id) ?? settings.phone, secret_set: Boolean(client_secret) || settings.secret_set, revision: settings.revision + 1 };
      }
      return Response.json(settings);
    }
    if (path === "/api/notifications/deliveries") return Response.json(rows);
    if (path.startsWith("/api/notifications/deliveries/") && init?.method === "POST") {
      const row = rows.find((value) => value.id === Number(path.split("/").at(-2)))!;
      row.state = "pending";
      return Response.json({ id: row.id, state: row.state });
    }
    if (path.startsWith("/api/notifications/deliveries/")) return Response.json(rows.find((row) => row.id === Number(path.split("/").at(-1))));
    if (path === "/api/notifications/bind-test") {
      if (options.failLookup) return Response.json({ detail: "查询接收人失败，请核对 qyapi_get_member_by_mobile 权限及通讯录授权范围" }, { status: 422 });
      const id = nextId++;
      recipients.set(id, "resolved-recipient");
      phones.set(id, JSON.parse(String(init?.body)).phone);
      rows.push({ id, channel: "dingtalk", title: "通知测试", state: options.testState ?? "pending", attempts: options.testState === "failed" ? 3 : 0, draft_test: 1, error: "" });
      return Response.json({ id, state: "pending" });
    }
    if (path === "/api/notifications/test") {
      const { channel, configuration } = JSON.parse(String(init?.body));
      const id = nextId++;
      if (configuration) recipients.set(id, configuration.user_id);
      rows.push({ id, channel, title: "通知测试", state: options.testState ?? "pending", attempts: options.testState === "failed" ? 3 : 0, draft_test: configuration ? 1 : 0, error: options.testState === "failed" ? "模拟钉钉拒绝" : "" });
      return Response.json({ id, state: "pending" });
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
async function fillDing() {
  fireEvent.click(await screen.findByRole("switch", { name: "钉钉通知" }));
  await waitFor(() => expect(screen.getByLabelText("Client Secret")).toBeEnabled());
  fireEvent.change(screen.getByLabelText("Client Secret"), { target: { value: "test-only-secret" } });
}
async function passDingTest() {
  fireEvent.click(screen.getByRole("button", { name: "发送测试消息" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "保存" })).toBeEnabled());
}
function puts(fetcher: ReturnType<typeof harness>) { return fetcher.mock.calls.filter(([, init]) => init?.method === "PUT"); }
it("masks a saved secret and only retrieves it on reveal without changing the draft", async () => {
  const fetcher = harness({ enabled: true, secret: true });
  const input = await screen.findByLabelText("Client Secret");
  expect(input).toHaveAttribute("placeholder", "••••••••");
  expect(input).toHaveAttribute("type", "password");
  expect(input).toHaveValue("");
  expect(fetcher.mock.calls.some(([path]) => path.endsWith("reveal-secret"))).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "显示 Client Secret" }));
  await waitFor(() => expect(input).toHaveValue("saved-only-secret"));
  expect(input).toHaveAttribute("type", "text");
  expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
  expect(fetcher.mock.calls.find(([path]) => path.endsWith("reveal-secret"))?.[1]).toMatchObject({ method: "POST", headers: expect.any(Headers) });
  fireEvent.click(screen.getByRole("button", { name: "隐藏 Client Secret" }));
  expect(input).toHaveValue("");
  expect(input).toHaveAttribute("type", "password");
  expect(puts(fetcher)).toHaveLength(0);
  fireEvent.click(screen.getByRole("button", { name: "显示 Client Secret" }));
  await waitFor(() => expect(input).toHaveValue("saved-only-secret"));
  fireEvent.click(screen.getByRole("button", { name: "完成" }));
  fireEvent.click(screen.getByRole("button", { name: "重新打开" }));
  fireEvent.click(screen.getByRole("button", { name: "通知" }));
  expect(await screen.findByLabelText("Client Secret")).toHaveValue("");
  expect(screen.getByLabelText("Client Secret")).toHaveAttribute("type", "password");
});
it("reveals a new draft locally and does not reveal another app's saved secret", async () => {
  const fetcher = harness({ enabled: true, secret: true });
  const input = await screen.findByLabelText("Client Secret");
  fireEvent.change(screen.getByLabelText("Client ID"), { target: { value: "another-app" } });
  expect(input).toHaveAttribute("placeholder", "填写应用密钥");
  expect(screen.getByRole("button", { name: "显示 Client Secret" })).toBeDisabled();
  fireEvent.change(input, { target: { value: "draft-only-secret" } });
  fireEvent.click(screen.getByRole("button", { name: "显示 Client Secret" }));
  expect(input).toHaveAttribute("type", "text");
  expect(input).toHaveValue("draft-only-secret");
  fireEvent.click(screen.getByRole("button", { name: "隐藏 Client Secret" }));
  expect(input).toHaveAttribute("type", "password");
  expect(input).toHaveValue("draft-only-secret");
  expect(fetcher.mock.calls.some(([path]) => path.endsWith("reveal-secret"))).toBe(false);
});
it("keeps the secret masked on a reveal failure and permits retry", async () => {
  const fetcher = harness({ enabled: true, secret: true, failReveal: true });
  const input = await screen.findByLabelText("Client Secret");
  fireEvent.click(screen.getByRole("button", { name: "显示 Client Secret" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Client Secret 无法解密，请重新填写。");
  expect(input).toHaveValue("");
  expect(input).toHaveAttribute("type", "password");
  fireEvent.click(screen.getByRole("button", { name: "显示 Client Secret" }));
  await waitFor(() => expect(fetcher.mock.calls.filter(([path]) => path.endsWith("reveal-secret"))).toHaveLength(2));
});
it("discards an in-flight reveal when the app changes", async () => {
  const fetcher = harness({ enabled: true, secret: true });
  const input = await screen.findByLabelText("Client Secret");
  const previous = fetcher.getMockImplementation()!;
  let resolve!: (response: Response) => void;
  fetcher.mockImplementation((path, init) => path.endsWith("reveal-secret") ? new Promise<Response>((done) => { resolve = done; }) : previous(path, init));
  fireEvent.click(screen.getByRole("button", { name: "显示 Client Secret" }));
  fireEvent.change(screen.getByLabelText("Client ID"), { target: { value: "another-app" } });
  resolve(Response.json({ client_secret: "old-app-secret" }));
  await waitFor(() => expect(fetcher.mock.calls.find(([path]) => path.endsWith("reveal-secret"))?.[1]?.signal?.aborted).toBe(true));
  expect(input).toHaveValue("");
  expect(input).toHaveAttribute("type", "password");
  expect(screen.getByRole("button", { name: "显示 Client Secret" })).toBeDisabled();
});
it("keeps all DingTalk fields locked until the switch is turned on, including first setup", async () => {
  const fetcher = harness({ empty: true });
  expect(await screen.findByLabelText("每天提醒时间")).toHaveValue("09:30");
  expect(screen.getByText(/截止前一天、当天及逾期每天提醒/)).toBeInTheDocument();
  for (const label of ["Client ID", "Client Secret", "RobotCode", "接收手机号"]) expect(screen.getByLabelText(label)).toBeDisabled();
  expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
  fireEvent.click(screen.getByRole("switch", { name: "钉钉通知" }));
  await waitFor(() => expect(screen.getByLabelText("Client ID")).toBeEnabled());
  expect(screen.getByRole("switch", { name: "钉钉通知" })).toBeChecked();
  for (const label of ["Client ID", "Client Secret", "RobotCode", "接收手机号"]) expect(screen.getByLabelText(label)).toBeEnabled();
  expect(puts(fetcher)).toHaveLength(1);
  expect(screen.getByRole("button", { name: "发送测试消息" })).toBeDisabled();
});
it("tests the current draft before saving and places Test immediately left of Save", async () => {
  const fetcher = harness({ testState: "sent" });
  await fillDing();
  const save = screen.getByRole("button", { name: "保存" });
  expect(save).toBeDisabled();
  const test = screen.getByRole("button", { name: "发送测试消息" });
  expect(test.nextElementSibling).toBe(save);
  expect(save.closest("section")).toHaveAttribute("aria-label", "钉钉通知设置");
  await passDingTest();
  expect(screen.getByText("测试通过，待保存").closest(".notification-config-actions")).not.toBeNull();
  expect(document.querySelector(".notification-settings > .notification-feedback")).toBeNull();
  expect(puts(fetcher)).toHaveLength(1);
  const request = fetcher.mock.calls.find(([path]) => path === "/api/notifications/test")!;
  expect(JSON.parse(String(request[1]?.body))).toMatchObject({ channel: "dingtalk", configuration: { client_secret: "test-only-secret" } });
  fireEvent.click(save);
  await waitFor(() => expect(screen.getByLabelText("Client Secret")).toHaveValue(""));
  expect(JSON.parse(String(puts(fetcher)[1][1]?.body))).toMatchObject({ dingtalk_enabled: true, client_secret: "test-only-secret", test_delivery_id: 7 });
});
it("does not unlock Save while a test is merely queued", async () => {
  harness(); await fillDing();
  fireEvent.click(screen.getByRole("button", { name: "发送测试消息" }));
  expect(await screen.findByText("等待发送", { selector: ".notification-config-status span" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "发送测试消息" })).toBeDisabled();
});
it("invalidates a successful test whenever a DingTalk field changes, even when changed back", async () => {
  harness({ testState: "sent" }); await fillDing(); await passDingTest();
  fireEvent.change(screen.getByLabelText("接收手机号"), { target: { value: "another-user" } });
  expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
  fireEvent.change(screen.getByLabelText("接收手机号"), { target: { value: "self-user" } });
  expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
});
it("retains inputs after a failed DingTalk test and allows another test without saving", async () => {
  harness({ testState: "failed" }); await fillDing();
  fireEvent.click(screen.getByRole("button", { name: "发送测试消息" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("模拟钉钉拒绝");
  expect(screen.getByLabelText("Client Secret")).toHaveValue("test-only-secret");
  expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "发送测试消息" })).toBeEnabled();
});
it("autosaves Windows and explicitly applies time without saving or relocking the DingTalk draft", async () => {
  const fetcher = harness({ testState: "sent" }); await fillDing();
  fireEvent.click(screen.getByRole("switch", { name: "Windows 通知" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "发送测试通知" })).toBeEnabled());
  expect(screen.getByLabelText("Client Secret")).toHaveValue("test-only-secret");
  expect(screen.getByLabelText("Client ID")).toBeEnabled();
  expect(screen.queryByRole("button", { name: "重新读取" })).not.toBeInTheDocument();
  expect(JSON.parse(String(puts(fetcher)[1][1]?.body))).toEqual({ windows_enabled: true });
  fireEvent.change(screen.getByLabelText("每天提醒时间"), { target: { value: "10:15" } });
  fireEvent.blur(screen.getByLabelText("每天提醒时间"));
  expect(puts(fetcher)).toHaveLength(2);
  fireEvent.click(screen.getByRole("button", { name: "应用" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "发送测试消息" })).toBeEnabled());
  await passDingTest(); fireEvent.click(screen.getByRole("button", { name: "保存" }));
  await waitFor(() => expect(screen.getByLabelText("Client Secret")).toHaveValue(""));
  expect(JSON.parse(String(puts(fetcher)[2][1]?.body))).toEqual({ notify_time: "10:15" });
  const body = JSON.parse(String(puts(fetcher)[3][1]?.body));
  expect(body).not.toHaveProperty("windows_enabled"); expect(body).not.toHaveProperty("notify_time");
  expect(new Headers(puts(fetcher)[3][1]?.headers).get("If-Match")).toBe("4");
});

it("keeps intermediate times local and applies only the final value once", async () => {
  let finish!: () => void;
  const fetcher = harness({ timeSaveWait: new Promise<void>((resolve) => { finish = resolve; }) });
  const time = await screen.findByLabelText("每天提醒时间");
  expect(screen.queryByRole("button", { name: "应用" })).not.toBeInTheDocument();
  for (const value of ["10:30", "10:31", "10:45"]) {
    fireEvent.change(time, { target: { value } });
    fireEvent.blur(time);
  }
  fireEvent.keyDown(time, { key: "Enter" });
  expect(puts(fetcher)).toHaveLength(0);
  fireEvent.click(screen.getByRole("button", { name: "应用" }));
  const pending = await screen.findByRole("button", { name: "应用中" });
  expect(pending).toBeDisabled();
  expect(time).toBeDisabled();
  fireEvent.click(pending);
  expect(puts(fetcher)).toHaveLength(1);
  expect(JSON.parse(String(puts(fetcher)[0][1]?.body))).toEqual({ notify_time: "10:45" });
  finish();
  await waitFor(() => expect(screen.queryByRole("button", { name: "应用中" })).not.toBeInTheDocument());
  expect(screen.queryByRole("button", { name: "应用" })).not.toBeInTheDocument();
});

it("does not apply a restored original time or a draft dismissed with the settings", async () => {
  const fetcher = harness();
  const time = await screen.findByLabelText("每天提醒时间");
  fireEvent.change(time, { target: { value: "10:45" } });
  fireEvent.change(time, { target: { value: "09:30" } });
  expect(screen.queryByRole("button", { name: "应用" })).not.toBeInTheDocument();
  fireEvent.change(time, { target: { value: "10:45" } });
  fireEvent.click(screen.getByRole("button", { name: "完成" }));
  fireEvent.click(screen.getByRole("button", { name: "重新打开" }));
  fireEvent.click(screen.getByRole("button", { name: "通知" }));
  expect(await screen.findByLabelText("每天提醒时间")).toHaveValue("09:30");
  expect(puts(fetcher)).toHaveLength(0);
});

it("preserves the time draft across switch and DingTalk configuration saves", async () => {
  const fetcher = harness({ testState: "sent" }); await fillDing();
  const time = screen.getByLabelText("每天提醒时间");
  fireEvent.change(time, { target: { value: "10:45" } });
  fireEvent.click(screen.getByRole("switch", { name: "Windows 通知" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "发送测试消息" })).toBeEnabled());
  expect(time).toHaveValue("10:45");
  await passDingTest(); fireEvent.click(screen.getByRole("button", { name: "保存" }));
  await waitFor(() => expect(screen.getByLabelText("Client Secret")).toHaveValue(""));
  expect(time).toHaveValue("10:45");
  expect(puts(fetcher).every(([, init]) => !("notify_time" in JSON.parse(String(init?.body))))).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "应用" }));
  await waitFor(() => expect(screen.queryByRole("button", { name: "应用" })).not.toBeInTheDocument());
  expect(JSON.parse(String(puts(fetcher).at(-1)?.[1]?.body))).toEqual({ notify_time: "10:45" });
  expect(new Headers(puts(fetcher).at(-1)?.[1]?.headers).get("If-Match")).toBe("4");
});

it("retains a failed time draft for retry", async () => {
  const options = { failPreference: true };
  const fetcher = harness(options);
  const time = await screen.findByLabelText("每天提醒时间");
  fireEvent.change(time, { target: { value: "10:45" } });
  fireEvent.click(screen.getByRole("button", { name: "应用" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("模拟保存失败");
  expect(time).toHaveValue("10:45");
  options.failPreference = false;
  fireEvent.click(screen.getByRole("button", { name: "应用" }));
  await waitFor(() => expect(screen.queryByRole("button", { name: "应用" })).not.toBeInTheDocument());
  expect(puts(fetcher)).toHaveLength(2);
});

it("keeps invalid time input separate from a tested DingTalk save", async () => {
  const fetcher = harness({ testState: "sent" }); await fillDing();
  const time = screen.getByLabelText("每天提醒时间");
  fireEvent.change(time, { target: { value: "" } });
  expect(screen.getByRole("button", { name: "应用" })).toBeDisabled();
  await passDingTest();
  fireEvent.keyDown(time, { key: "Enter" });
  expect(puts(fetcher)).toHaveLength(1);
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  await waitFor(() => expect(screen.getByLabelText("Client Secret")).toHaveValue(""));
  expect(puts(fetcher)).toHaveLength(2);
  expect(JSON.parse(String(puts(fetcher)[1][1]?.body))).not.toHaveProperty("notify_time");
  expect(time).toHaveValue("");
});

it("keeps the chosen time on conflict and retries with the current revision", async () => {
  const fetcher = harness({ conflictPreference: true });
  const time = await screen.findByLabelText("每天提醒时间");
  fireEvent.change(time, { target: { value: "10:45" } });
  fireEvent.click(screen.getByRole("button", { name: "应用" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("请核对提醒时间后重试");
  expect(time).toHaveValue("10:45");
  fireEvent.click(screen.getByRole("button", { name: "应用" }));
  await waitFor(() => expect(screen.queryByRole("button", { name: "应用" })).not.toBeInTheDocument());
  expect(new Headers(puts(fetcher)[1][1]?.headers).get("If-Match")).toBe("2");
});
it("retains both saved switches on close while discarding unsaved credential inputs", async () => {
  harness(); await fillDing();
  fireEvent.change(screen.getByLabelText("Client ID"), { target: { value: "unsaved-client" } });
  fireEvent.click(screen.getByRole("switch", { name: "Windows 通知" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "发送测试通知" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "完成" })); fireEvent.click(screen.getByRole("button", { name: "重新打开" }));
  fireEvent.click(screen.getByRole("button", { name: "通知" }));
  expect(await screen.findByLabelText("Client ID")).toHaveValue("test-client");
  expect(screen.getByLabelText("Client ID")).toBeEnabled();
  expect(screen.getByRole("switch", { name: "Windows 通知" })).toBeChecked();
  expect(screen.getByRole("switch", { name: "钉钉通知" })).toBeChecked();
});
it("keeps tested inputs retryable after a save failure", async () => {
  harness({ failSave: true, testState: "sent" }); await fillDing(); await passDingTest();
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("模拟保存失败");
  expect(screen.getByLabelText("Client Secret")).toHaveValue("test-only-secret");
  expect(screen.getByRole("button", { name: "保存" })).toBeEnabled();
});
it("requires a new test after a conflicting save while keeping the draft", async () => {
  harness({ conflictSave: true, testState: "sent" }); await fillDing(); await passDingTest();
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("钉钉输入已保留");
  expect(screen.getByLabelText("每天提醒时间")).toHaveValue("11:00");
  expect(screen.getByLabelText("Client Secret")).toHaveValue("test-only-secret");
  expect(screen.getByLabelText("Client Secret")).toBeEnabled();
  expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
});
it("disables persisted DingTalk immediately and locks the inputs", async () => {
  const fetcher = harness({ enabled: true, secret: true });
  fireEvent.click(await screen.findByRole("switch", { name: "钉钉通知" }));
  await waitFor(() => expect(screen.getByRole("switch", { name: "钉钉通知" })).toBeEnabled());
  expect(screen.getByLabelText("Client ID")).toBeDisabled();
  expect(JSON.parse(String(puts(fetcher)[0][1]?.body))).toEqual({ dingtalk_enabled: false });
});
it("allows Windows testing immediately after its switch is saved", async () => {
  const fetcher = harness(); fireEvent.click(await screen.findByRole("switch", { name: "Windows 通知" }));
  const test = screen.getByRole("button", { name: "发送测试通知" });
  await waitFor(() => expect(test).toBeEnabled()); fireEvent.click(test);
  expect(await within(screen.getByRole("region", { name: "Windows 通知设置" })).findByText("等待发送")).toBeInTheDocument();
  expect(fetcher.mock.calls.some(([path]) => path === "/api/notifications/test")).toBe(true);
});
it("keeps tests disabled when the native worker is unavailable", async () => {
  harness({ available: false }); await fillDing();
  expect(screen.getByRole("alert")).toHaveTextContent("通知后台未运行");
  expect(screen.getByRole("button", { name: "发送测试消息" })).toBeDisabled();
});

it("directly disables every input and rejects edits while DingTalk is off", async () => {
  harness();
  const clientId = await screen.findByLabelText("Client ID");
  for (const label of ["Client ID", "Client Secret", "RobotCode", "接收手机号"]) {
    expect((screen.getByLabelText(label) as HTMLInputElement).disabled).toBe(true);
  }
  expect(clientId.closest("fieldset")).toHaveAttribute("inert");
  fireEvent.change(clientId, { target: { value: "blocked-edit" } });
  expect(clientId).toHaveValue("test-client");
  fireEvent.click(screen.getByRole("switch", { name: "钉钉通知" }));
  await waitFor(() => expect(clientId).toBeEnabled());
  expect(clientId.closest("fieldset")).not.toHaveAttribute("inert");
  expect((clientId as HTMLInputElement).disabled).toBe(false);
  fireEvent.change(clientId, { target: { value: "editable-client" } });
  expect(clientId).toHaveValue("editable-client");
  fireEvent.click(screen.getByRole("switch", { name: "钉钉通知" }));
  await waitFor(() => expect(screen.getByRole("switch", { name: "钉钉通知" })).not.toBeChecked());
  expect(clientId).toBeDisabled();
  expect(clientId).toHaveValue("editable-client");
});

it("shows record counts, local processing time and retries only the selected ordinary failure", async () => {
  vi.stubEnv("TZ", "Asia/Shanghai");
  const fetcher = harness({ rows: [
    { id: 30, title: "数据库巡检报告", channel: "dingtalk", state: "sent", attempts: 1, draft_test: 0, error: "", updated_at: "2025-12-01 01:30:00" },
    { id: 29, title: "月度归档检查", channel: "windows", state: "failed", attempts: 3, draft_test: 0, error: "模拟系统通知失败", updated_at: "2025-12-01 01:31:00" },
    { id: 28, title: "通知测试", channel: "dingtalk", state: "failed", attempts: 3, draft_test: 1, error: "模拟钉钉拒绝", updated_at: "2025-12-01 01:32:00" },
  ] });
  const summary = await screen.findByText("最近发送记录");
  await waitFor(() => expect(summary).toHaveTextContent("3 条"));
  fireEvent.click(summary);
  const list = screen.getByRole("region", { name: "最近发送记录列表" });
  expect(within(list).getAllByRole("listitem")).toHaveLength(3);
  expect(within(list).getByText("数据库巡检报告")).toHaveAttribute("title", "数据库巡检报告");
  const time = within(list).getByText("2025-12-01 09:30");
  expect(time).toHaveAttribute("datetime", "2025-12-01T01:30:00.000Z");
  expect(time).toHaveAttribute("title", expect.stringContaining("最近处理时间"));
  expect(within(list).getAllByRole("button", { name: "重试" })).toHaveLength(1);
  fireEvent.click(within(list).getByRole("button", { name: "重试" }));
  await waitFor(() => expect(fetcher.mock.calls.some(([path]) => path === "/api/notifications/deliveries/29/retry")).toBe(true));
});
it("keeps records with missing timestamps readable and only shows errors for failed records", async () => {
  harness({ rows: [{ id: 1, title: "已取消任务", channel: "windows", state: "skipped", attempts: 0, draft_test: 0, error: "旧错误", updated_at: "invalid" }] });
  const summary = await screen.findByText("最近发送记录"); fireEvent.click(summary);
  const list = await screen.findByRole("region", { name: "最近发送记录列表" });
  expect(within(list).getByText("已取消任务")).toBeInTheDocument();
  expect(within(list).getByText("已取消")).toBeInTheDocument();
  expect(within(list).queryByText("旧错误")).not.toBeInTheDocument();
  expect(list.querySelector("time")).toBeNull();
});

it("binds an initial recipient by phone, tests, and saves without exposing or requiring a manual UserID", async () => {
  const fetcher = harness({ empty: true, testState: "sent" });
  fireEvent.click(await screen.findByRole("switch", { name: "钉钉通知" }));
  await waitFor(() => expect(screen.getByLabelText("Client ID")).toBeEnabled());
  for (const [label, value] of [["Client ID", "test-client"], ["Client Secret", "test-only-secret"], ["RobotCode", "test-robot"], ["接收手机号", "13800000000"]]) {
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  }
  expect(screen.queryByLabelText("接收人 UserID")).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "发送测试消息" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "保存" })).toBeEnabled());
  expect(puts(fetcher)).toHaveLength(1);
  const request = fetcher.mock.calls.find(([path]) => path === "/api/notifications/bind-test")!;
  expect(JSON.parse(String(request[1]?.body))).toEqual({ client_id: "test-client", client_secret: "test-only-secret", robot_code: "test-robot", phone: "13800000000" });
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  await waitFor(() => expect(screen.getByLabelText("Client Secret")).toHaveValue(""));
  expect(screen.getByLabelText("接收手机号")).toHaveValue("13800000000");
  fireEvent.click(screen.getByRole("button", { name: "完成" })); fireEvent.click(screen.getByRole("button", { name: "重新打开" }));
  fireEvent.click(screen.getByRole("button", { name: "通知" }));
  expect(await screen.findByLabelText("接收手机号")).toHaveValue("13800000000");
  const saved = JSON.parse(String(puts(fetcher)[1][1]?.body));
  expect(saved).not.toHaveProperty("phone"); expect(saved).not.toHaveProperty("user_id");
  fireEvent.click(screen.getByRole("button", { name: "发送测试消息" }));
  await waitFor(() => expect(fetcher.mock.calls.some(([path]) => path === "/api/notifications/test")).toBe(true));
  expect(fetcher.mock.calls.filter(([path]) => path === "/api/notifications/bind-test")).toHaveLength(1);
});
it("keeps the old binding and unsaved phone when a replacement lookup fails", async () => {
  const fetcher = harness({ enabled: true, secret: true, failLookup: true });
  fireEvent.change(await screen.findByLabelText("接收手机号"), { target: { value: "13800000000" } });
  fireEvent.click(screen.getByRole("button", { name: "发送测试消息" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("qyapi_get_member_by_mobile");
  expect(screen.getByLabelText("接收手机号")).toHaveValue("13800000000");
  expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
  expect(puts(fetcher)).toHaveLength(0);
});

it("keeps the saved phone when replacing the recipient fails and the settings are reopened", async () => {
  harness({ enabled: true, secret: true, phone: "13800000000", failLookup: true });
  fireEvent.change(await screen.findByLabelText("接收手机号"), { target: { value: "13900000000" } });
  fireEvent.click(screen.getByRole("button", { name: "发送测试消息" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("查询接收人失败");
  fireEvent.click(screen.getByRole("button", { name: "完成" })); fireEvent.click(screen.getByRole("button", { name: "重新打开" }));
  fireEvent.click(screen.getByRole("button", { name: "通知" }));
  expect(await screen.findByLabelText("接收手机号")).toHaveValue("13800000000");
});

it("immediately reenables a valid saved DingTalk configuration without requiring another test", async () => {
  const fetcher = harness({ secret: true, phone: "13800000000" });
  fireEvent.click(await screen.findByRole("switch", { name: "钉钉通知" }));
  await waitFor(() => expect(puts(fetcher)).toHaveLength(1));
  await waitFor(() => expect(screen.getByRole("switch", { name: "钉钉通知" })).toBeEnabled());
  expect(JSON.parse(String(puts(fetcher)[0][1]?.body))).toEqual({ dingtalk_enabled: true });
  expect(screen.getByRole("switch", { name: "钉钉通知" })).toBeChecked();
  expect(screen.getByLabelText("接收手机号")).toHaveValue("13800000000");
  expect(fetcher.mock.calls.some(([path]) => path === "/api/notifications/bind-test" || path === "/api/notifications/test")).toBe(false);
});

it("saves a DingTalk switch even while the credential form contains unsaved edits", async () => {
  const fetcher = harness({ enabled: true, secret: true, phone: "13800000000" });
  fireEvent.change(await screen.findByLabelText("Client Secret"), { target: { value: "unsaved-secret" } });
  fireEvent.click(screen.getByRole("switch", { name: "钉钉通知" }));
  await waitFor(() => expect(screen.getByRole("switch", { name: "钉钉通知" })).not.toBeChecked());
  fireEvent.click(screen.getByRole("switch", { name: "钉钉通知" }));
  await waitFor(() => expect(screen.getByLabelText("Client Secret")).toBeEnabled());
  expect(puts(fetcher).map(([, init]) => JSON.parse(String(init?.body)))).toEqual([{ dingtalk_enabled: false }, { dingtalk_enabled: true }]);
  expect(screen.getByLabelText("Client Secret")).toHaveValue("unsaved-secret");
  expect(screen.getByText("已保存").closest(".settings-toast")).not.toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "关闭设置" }));
  fireEvent.click(screen.getByRole("button", { name: "重新打开" })); fireEvent.click(screen.getByRole("button", { name: "通知" }));
  expect(await screen.findByRole("switch", { name: "钉钉通知" })).toBeChecked();
  expect(screen.getByLabelText("Client Secret")).toHaveValue("");
});
it("does not claim a switch was saved if the preference write fails", async () => {
  harness({ failPreference: true });
  fireEvent.click(await screen.findByRole("switch", { name: "Windows 通知" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("模拟保存失败");
  expect(screen.getByRole("switch", { name: "Windows 通知" })).not.toBeChecked();
  expect(screen.queryByText("已保存")).not.toBeInTheDocument();
});

it("keeps Windows test results in its heading and DingTalk results on the left of its footer", async () => {
  harness({ enabled: true, secret: true, testState: "sent" });
  fireEvent.click(await screen.findByRole("switch", { name: "Windows 通知" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "发送测试通知" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "发送测试通知" }));
  const windows = await within(screen.getByRole("region", { name: "Windows 通知设置" })).findByText("已提交 Windows");
  expect(windows.closest(".notification-channel-actions")).not.toBeNull();
  expect(windows.closest(".notification-test-success")).not.toBeNull();
  fireEvent.change(screen.getByLabelText("Client Secret"), { target: { value: "changed-secret" } });
  await passDingTest();
  const ding = screen.getByText("测试通过，待保存");
  expect(ding.closest(".notification-config-actions")).not.toBeNull();
  expect(ding.closest(".notification-config-buttons")).toBeNull();
  expect(ding.closest(".notification-test-success")).not.toBeNull();
  expect(document.querySelectorAll(".notification-settings > .notification-feedback")).toHaveLength(0);
});

it("places reminder write errors beside the time input and allows retry", async () => {
  const fetcher = harness({ failPreference: true });
  const time = await screen.findByLabelText("每天提醒时间");
  fireEvent.change(time, { target: { value: "10:45" } });
  fireEvent.click(screen.getByRole("button", { name: "应用" }));
  const error = await screen.findByRole("alert");
  expect(error.previousElementSibling).toHaveClass("notification-policy");
  expect(error.nextElementSibling).toHaveAttribute("aria-label", "Windows 通知设置");
  expect(time).toHaveValue("10:45");
  await waitFor(() => expect(screen.getByRole("button", { name: "应用" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "应用" }));
  await waitFor(() => expect(puts(fetcher)).toHaveLength(2));
});
