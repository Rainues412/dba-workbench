import { type FormEvent, useEffect, useId, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api, ApiError, jsonBody } from "../api/client";
import { PreferenceToggle } from "./PreferenceToggle";

type Settings = {
  windows_enabled: boolean; dingtalk_enabled: boolean; notify_time: string; client_id: string; robot_code: string;
  user_id: string; secret_set: boolean; revision: number; worker_available: boolean;
};
type Draft = Pick<Settings, "windows_enabled" | "dingtalk_enabled" | "notify_time" | "client_id" | "robot_code" | "user_id" | "revision"> & { client_secret: string; clear_secret: boolean };
type Delivery = { id: number; title: string; channel: "windows" | "dingtalk"; state: string; error: string; attempts: number; updated_at: string };
const root = "/api/notifications";
function draftOf(s: Settings): Draft {
  return { windows_enabled: s.windows_enabled, dingtalk_enabled: s.dingtalk_enabled, notify_time: s.notify_time, client_id: s.client_id,
    robot_code: s.robot_code, user_id: s.user_id, revision: s.revision, client_secret: "", clear_secret: false };
}
function stateLabel(d: Delivery) {
  return d.state === "sent" ? d.channel === "windows" ? "已提交 Windows" : "钉钉已受理"
    : d.state === "pending" ? "等待发送" : d.state === "sending" ? "正在发送"
    : d.state === "skipped" ? "已取消" : d.attempts < 3 ? "发送失败，等待重试" : "发送失败";
}
export function NotificationSettings() {
  const formId = useId();
  const client = useQueryClient();
  const settings = useQuery({ queryKey: ["notifications", "settings"], queryFn: ({ signal }) => api<Settings>(`${root}/settings`, { signal }), refetchInterval: 15000 });
  const history = useQuery({ queryKey: ["notifications", "deliveries"], queryFn: ({ signal }) => api<Delivery[]>(`${root}/deliveries`, { signal }), refetchInterval: 4000 });
  const [draft, setDraft] = useState<Draft>();
  const [busy, setBusy] = useState(false);
  const inFlight = useRef(false);
  const [error, setError] = useState("");
  const [saved, setSaved] = useState(false);
  const [testId, setTestId] = useState<number>();
  useEffect(() => { if (settings.data && !draft) setDraft(draftOf(settings.data)); }, [settings.data, draft]);
  useEffect(() => { if (!saved) return; const timer = window.setTimeout(() => setSaved(false), 1800); return () => window.clearTimeout(timer); }, [saved]);
  if (settings.isPending || (!draft && !settings.isError)) return <p role="status">正在读取通知设置…</p>;
  if (settings.isError || !draft) return <p role="alert">无法读取通知设置。<button className="button" onClick={() => void settings.refetch()}>重试</button></p>;
  const current = draft;
  const dirty = Boolean(settings.data && (current.client_id !== settings.data.client_id || current.robot_code !== settings.data.robot_code || current.user_id !== settings.data.user_id || current.client_secret || current.clear_secret));
  const test = history.data?.find((d) => d.id === testId);
  function change<K extends keyof Draft>(key: K, value: Draft[K]) { setDraft({ ...current, [key]: value }); setSaved(false); }
  async function refreshConflict(cause: unknown) {
    if (!(cause instanceof ApiError) || cause.status !== 409) return;
    const result = await settings.refetch();
    if (result.data) {
      const next = result.data;
      setDraft((value) => value && { ...value, revision: next.revision, windows_enabled: next.windows_enabled, dingtalk_enabled: next.dingtalk_enabled, notify_time: next.notify_time });
      setError("通知设置已更新，请核对后重试；钉钉输入已保留。");
    }
  }
  async function save(event: FormEvent) {
    event.preventDefault(); if (inFlight.current) return;
    inFlight.current = true; setBusy(true); setError(""); setSaved(false);
    try {
      const { revision, client_id, client_secret, robot_code, user_id, clear_secret } = current;
      const changes = { client_id, client_secret, robot_code, user_id, clear_secret };
      const next = await api<Settings>(`${root}/settings`, { method: "PUT", revision, body: jsonBody(changes) });
      client.setQueryData(["notifications", "settings"], next); setDraft(draftOf(next)); setSaved(true);
    } catch (cause) { setError(cause instanceof Error ? cause.message : "保存失败，请重试。"); await refreshConflict(cause); }
    finally { inFlight.current = false; setBusy(false); }
  }
  async function send(channel: string, retryId?: number) {
    if (inFlight.current) return;
    inFlight.current = true; setBusy(true); setError(""); setTestId(undefined);
    try {
      const next = await api<{ id: number }>(retryId ? `${root}/deliveries/${retryId}/retry` : `${root}/test`, { method: "POST", body: jsonBody({ channel }) });
      setTestId(next.id); await history.refetch();
    } catch (cause) { setError(cause instanceof Error ? cause.message : "提交失败，请重试。"); }
    finally { inFlight.current = false; setBusy(false); }
  }
  async function savePreference(changes: Partial<Pick<Settings, "windows_enabled" | "dingtalk_enabled" | "notify_time">>) {
    if (inFlight.current) return;
    inFlight.current = true; setBusy(true); setError("");
    try {
      const next = await api<Settings>(`${root}/settings`, { method: "PUT", revision: current.revision, body: jsonBody(changes) });
      client.setQueryData(["notifications", "settings"], next);
      setDraft((value) => value && { ...value, windows_enabled: next.windows_enabled, dingtalk_enabled: next.dingtalk_enabled, notify_time: next.notify_time, revision: next.revision });
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "设置保存失败，请重试。");
      await refreshConflict(cause);
      if (changes.notify_time !== undefined && !(cause instanceof ApiError && cause.status === 409)) setDraft((value) => value && { ...value, notify_time: settings.data!.notify_time });
    } finally { inFlight.current = false; setBusy(false); }
  }
  return <div className="notification-settings">
    {!settings.data?.worker_available && <p role="alert">通知后台未运行，请启动原生桌面工作台。</p>}
    <form id={formId} onSubmit={(event) => void save(event)}>
      <div className="notification-schedule">
        <label htmlFor={`${formId}-time`}>每天提醒时间</label>
        <input id={`${formId}-time`} aria-label="每天提醒时间" type="time" required value={current.notify_time} disabled={busy} onChange={(e) => change("notify_time", e.target.value)} onBlur={() => { if (current.notify_time !== settings.data?.notify_time) void savePreference({ notify_time: current.notify_time }); }} />
      </div>
      <p className="notification-policy">截止前一天、当天及逾期每天提醒。驻留托盘时发送，当日漏发会补发。</p>
      <section className="notification-channel" aria-label="Windows 通知设置">
        <div className="notification-channel-heading"><strong>Windows 通知</strong><div className="notification-channel-actions">
          <button type="button" className="button notification-test" aria-label="测试 Windows 通知" disabled={busy || !settings.data?.worker_available || !current.windows_enabled} onClick={() => void send("windows")}>测试</button>
          <PreferenceToggle label="Windows 通知" checked={current.windows_enabled} disabled={busy} onChange={(enabled) => void savePreference({ windows_enabled: enabled })} />
        </div></div>
      </section>
      <section className="notification-channel" aria-label="钉钉通知设置">
        <div className="notification-channel-heading"><strong>钉钉单聊通知</strong><div className="notification-channel-actions">
          <button type="button" className="button notification-test" aria-label="测试钉钉通知" disabled={busy || dirty || !settings.data?.worker_available || !current.dingtalk_enabled} onClick={() => void send("dingtalk")}>测试</button>
          <PreferenceToggle label="钉钉单聊通知" checked={current.dingtalk_enabled} disabled={busy} onChange={(enabled) => void savePreference({ dingtalk_enabled: enabled })} />
        </div></div>
        <fieldset className="notification-credentials" aria-label="钉钉应用机器人" disabled={busy}>
          <label>Client ID<input autoComplete="off" maxLength={256} value={current.client_id} onChange={(e) => change("client_id", e.target.value)} /></label>
          <label>Client Secret<input type="password" autoComplete="new-password" maxLength={2048} placeholder={settings.data?.secret_set ? "已保存，留空保留" : "填写应用密钥"} value={current.client_secret} onChange={(e) => change("client_secret", e.target.value)} /></label>
          <label>RobotCode<input autoComplete="off" maxLength={256} value={current.robot_code} onChange={(e) => change("robot_code", e.target.value)} /></label>
          <label>接收人 UserID<input autoComplete="off" maxLength={256} value={current.user_id} onChange={(e) => change("user_id", e.target.value)} /></label>
          {settings.data?.secret_set && <label className="notification-clear"><input type="checkbox" checked={current.clear_secret} onChange={(e) => change("clear_secret", e.target.checked)} />清除已保存密钥（需关闭钉钉通知）</label>}
        </fieldset>
        <div className="notification-config-actions"><span className="notification-save-status" role="status">{saved ? "已保存" : ""}</span>
          <button type="submit" className="button primary" disabled={busy || !dirty}>保存钉钉配置</button>
        </div>
      </section>
    </form>
    {error && <p className="notification-feedback" role="alert">{error}</p>}
    {testId && <p className="notification-feedback" role={test?.state === "failed" ? "alert" : "status"}>{test ? stateLabel(test) : "等待发送"}{test?.error ? `：${test.error}` : ""}</p>}
    <details className="notification-history"><summary>最近发送记录</summary>
      {history.isError ? <p role="alert">无法读取发送记录。<button className="button" onClick={() => void history.refetch()}>重试</button></p>
        : !history.data?.length ? <p className="muted">暂无发送记录</p> : <ul>{history.data.map((d) => <li key={d.id}>
          <div><strong title={d.title}>{d.title}</strong><span>{d.channel === "windows" ? "Windows" : "钉钉"} · {stateLabel(d)}</span>{d.error && <small>{d.error}</small>}</div>
          {d.state === "failed" && <button className="button" disabled={busy || (d.channel === "dingtalk" && dirty) || !settings.data?.worker_available} onClick={() => void send(d.channel, d.id)}>重试</button>}
        </li>)}</ul>}
    </details>
  </div>;
}
