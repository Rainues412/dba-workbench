import { type FormEvent, useEffect, useId, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { CheckCircle2, Eye, EyeOff } from "lucide-react";
import { api, ApiError, jsonBody } from "../api/client";
import { PreferenceToggle } from "./PreferenceToggle";

type Settings = {
  windows_enabled: boolean;
  dingtalk_enabled: boolean;
  notify_time: string;
  client_id: string;
  robot_code: string;
  user_id: string;
  phone: string;
  phone_unavailable?: boolean;
  secret_set: boolean;
  revision: number;
  worker_available: boolean;
};
type Draft = Pick<Settings, "windows_enabled" | "dingtalk_enabled" | "client_id" | "robot_code" | "revision"> & {
  client_secret: string;
  phone: string;
};
type Delivery = {
  id: number;
  title: string;
  channel: "windows" | "dingtalk";
  state: string;
  error: string;
  attempts: number;
  draft_test: number;
  updated_at: string;
};
const root = "/api/notifications";
function draftOf(s: Settings): Draft {
  return {
    windows_enabled: s.windows_enabled,
    dingtalk_enabled: s.dingtalk_enabled,
    client_id: s.client_id,
    robot_code: s.robot_code,
    phone: s.phone ?? "",
    revision: s.revision,
    client_secret: "",
  };
}
function stateLabel(d: Delivery) {
  return d.state === "sent"
    ? d.channel === "windows"
      ? "已提交 Windows"
      : "钉钉已受理"
    : d.state === "pending"
      ? "等待发送"
      : d.state === "sending"
        ? "正在发送"
        : d.state === "skipped"
          ? "已取消"
          : d.attempts < 3
            ? "发送失败，等待重试"
            : "发送失败";
}
function deliveryTime(value?: string) {
  if (!value) return undefined;
  const timestamp = value.trim().replace(" ", "T");
  // SQLite CURRENT_TIMESTAMP has no suffix and represents UTC.
  const date = new Date(/(?:Z|[+-]\d{2}:?\d{2})$/i.test(timestamp) ? timestamp : `${timestamp}Z`);
  if (Number.isNaN(date.getTime())) return undefined;
  const now = new Date();
  const today = date.toDateString() === now.toDateString();
  const monthDay = `${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
  const day = today
    ? "今天"
    : date.getFullYear() === now.getFullYear()
      ? monthDay
      : `${date.getFullYear()}-${monthDay}`;
  const clock = date.toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit", hour12: false });
  return { iso: date.toISOString(), label: `${day} ${clock}`, full: date.toLocaleString("zh-CN", { hour12: false }) };
}
function deliveryTone(state: string) {
  return state === "sent"
    ? "status-success"
    : state === "failed"
      ? "status-danger"
      : state === "sending"
        ? "status-info"
        : "";
}
export function NotificationSettings({ onPreferenceSaved }: { onPreferenceSaved?: () => void }) {
  const formId = useId();
  const client = useQueryClient();
  const settings = useQuery({
    queryKey: ["notifications", "settings"],
    queryFn: ({ signal }) => api<Settings>(`${root}/settings`, { signal }),
    refetchInterval: 15000,
  });
  const history = useQuery({
    queryKey: ["notifications", "deliveries"],
    queryFn: ({ signal }) => api<Delivery[]>(`${root}/deliveries`, { signal }),
    refetchInterval: 4000,
  });
  const [draft, setDraft] = useState<Draft>();
  const [timeDraft, setTimeDraft] = useState<string>();
  const [applyingTime, setApplyingTime] = useState(false);
  const [busy, setBusy] = useState(false);
  const [lookupPending, setLookupPending] = useState(false);
  const inFlight = useRef(false);
  const [error, setError] = useState("");
  const [errorScope, setErrorScope] = useState("time");
  const [pendingAction, setPendingAction] = useState("");
  const [testId, setTestId] = useState<number>();
  const [dingTestId, setDingTestId] = useState<number>();
  const [secretVisible, setSecretVisible] = useState(false);
  useEffect(() => {
    setSecretVisible(false);
  }, [settings.data?.revision, settings.data?.client_id, draft?.client_id, draft?.dingtalk_enabled]);
  const resultQuery = (id?: number) => ({
    queryKey: ["notifications", "test", id],
    queryFn: ({ signal }: { signal: AbortSignal }) => api<Delivery>(`${root}/deliveries/${id}`, { signal }),
    enabled: id !== undefined,
    refetchInterval: (query: { state: { data?: Delivery; status: string } }): number | false => {
      if (query.state.status === "error") return false;
      return !query.state.data || ["pending", "sending"].includes(query.state.data.state) ? 1000 : false;
    },
  });
  const testStatus = useQuery(resultQuery(testId));
  const dingStatus = useQuery(resultQuery(dingTestId));
  useEffect(() => {
    if (settings.data && !draft) setDraft(draftOf(settings.data));
  }, [settings.data, draft]);
  if (settings.isPending || (!draft && !settings.isError)) return <p role="status">正在读取通知设置…</p>;
  if (settings.isError || !draft)
    return (
      <p role="alert">
        无法读取通知设置。
        <button className="button" onClick={() => void settings.refetch()}>
          重试
        </button>
      </p>
    );
  const current = draft;
  const reminderTime = timeDraft ?? settings.data!.notify_time;
  const timeChanged = reminderTime !== settings.data!.notify_time;
  const timeValid = /^(?:[01]\d|2[0-3]):[0-5]\d$/.test(reminderTime);
  const credentialsDisabled = busy || !current.dingtalk_enabled;
  const savedSecretAvailable = Boolean(
    settings.data?.secret_set && current.client_id.trim() === settings.data.client_id,
  );
  const dirty = Boolean(
    settings.data &&
    (current.client_id !== settings.data.client_id ||
      current.robot_code !== settings.data.robot_code ||
      current.phone.trim() !== (settings.data.phone ?? "") ||
      current.client_secret),
  );
  const dirtyDing = dirty || current.dingtalk_enabled !== settings.data?.dingtalk_enabled;
  const test = testStatus.data;
  const windowsTest =
    testId !== undefined && testId !== dingTestId && !test?.draft_test && (!test || test.channel === "windows");
  const dingPassed = dingTestId !== undefined && dingStatus.data?.state === "sent";
  const dingPending =
    dingTestId !== undefined &&
    !dingStatus.isError &&
    (!dingStatus.data || ["pending", "sending"].includes(dingStatus.data.state));
  const binding =
    current.phone.trim() !== (settings.data?.phone ?? "") ||
    !settings.data?.user_id ||
    current.client_id.trim() !== settings.data?.client_id;
  const recipientReady = binding
    ? /^\+?[0-9]{7,20}$/.test(current.phone.trim())
    : current.client_id.trim() === settings.data?.client_id;
  const completeDing = Boolean(
    current.client_id.trim() &&
    current.robot_code.trim() &&
    recipientReady &&
    (current.client_secret || (settings.data?.secret_set && current.client_id.trim() === settings.data.client_id)),
  );
  const dingResult = dingStatus.data;
  const dingFeedbackError =
    current.dingtalk_enabled && dingTestId !== undefined && (dingStatus.isError || dingResult?.state === "failed");
  const dingFeedback = !current.dingtalk_enabled
    ? ""
    : lookupPending
      ? "正在查询接收人…"
      : dingStatus.isError && dingTestId !== undefined
        ? "无法读取测试结果"
        : dingPassed
          ? dirtyDing
            ? "测试通过，待保存"
            : "测试通过"
          : dingTestId !== undefined && dingResult
            ? `${stateLabel(dingResult)}${dingResult.error ? `：${dingResult.error}` : ""}`
            : dingPending
              ? "等待发送"
              : dirtyDing || !settings.data?.secret_set || !settings.data?.user_id
                ? "测试通过后即可保存"
                : "";
  function change<K extends keyof Draft>(key: K, value: Draft[K]) {
    const credential = ["client_id", "client_secret", "robot_code", "phone"].includes(key);
    if (credential && credentialsDisabled) return;
    if (key === "client_secret" && !value) setSecretVisible(false);
    setDraft({ ...current, [key]: value });
    if (credential) setDingTestId(undefined);
  }
  async function refreshConflict(cause: unknown) {
    if (!(cause instanceof ApiError) || cause.status !== 409) return;
    const result = await settings.refetch();
    if (result.data) {
      const next = result.data;
      setDraft(
        (value) =>
          value && {
            ...value,
            revision: next.revision,
            windows_enabled: next.windows_enabled,
            dingtalk_enabled: next.dingtalk_enabled,
          },
      );
      setDingTestId(undefined);
      setError(
        timeDraft !== undefined
          ? "通知设置已更新，请核对提醒时间后重试；输入已保留。"
          : "通知设置已更新，请核对后重试；钉钉输入已保留。",
      );
    }
  }
  async function save(event: FormEvent) {
    event.preventDefault();
    if (inFlight.current || !current.dingtalk_enabled || !dingPassed || !dirtyDing) return;
    inFlight.current = true;
    setBusy(true);
    setPendingAction("save-dingtalk");
    setErrorScope("dingtalk");
    setError("");
    try {
      const { revision, client_id, client_secret, robot_code } = current;
      const changes = { dingtalk_enabled: true, client_id, client_secret, robot_code, test_delivery_id: dingTestId };
      const next = await api<Settings>(`${root}/settings`, { method: "PUT", revision, body: jsonBody(changes) });
      client.setQueryData(["notifications", "settings"], next);
      setDraft(draftOf(next));
      setDingTestId(undefined);
      onPreferenceSaved?.();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "保存失败，请重试。");
      if (cause instanceof ApiError && cause.status === 422) setDingTestId(undefined);
      await refreshConflict(cause);
    } finally {
      inFlight.current = false;
      setBusy(false);
      setPendingAction("");
    }
  }
  async function send(channel: string, retryId?: number) {
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    setPendingAction(channel);
    setErrorScope(retryId ? "history" : channel);
    setError("");
    setTestId(undefined);
    try {
      const configuration =
        channel === "dingtalk" && !retryId
          ? {
              client_id: current.client_id,
              client_secret: current.client_secret,
              robot_code: current.robot_code,
              user_id: settings.data!.user_id,
            }
          : undefined;
      if (configuration) setDingTestId(undefined);
      const bind = configuration && binding;
      if (bind) setLookupPending(true);
      const url = retryId ? `${root}/deliveries/${retryId}/retry` : bind ? `${root}/bind-test` : `${root}/test`;
      const payload = bind
        ? {
            client_id: current.client_id,
            client_secret: current.client_secret,
            robot_code: current.robot_code,
            phone: current.phone.trim(),
          }
        : { channel, ...(configuration ? { configuration } : {}) };
      const next = await api<{ id: number }>(url, {
        method: "POST",
        ...(bind ? { revision: current.revision } : {}),
        body: jsonBody(payload),
      });
      setTestId(next.id);
      if (configuration) setDingTestId(next.id);
      await history.refetch();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "提交失败，请重试。");
      await refreshConflict(cause);
    } finally {
      inFlight.current = false;
      setBusy(false);
      setLookupPending(false);
      setPendingAction("");
    }
  }
  async function savePreference(
    changes: Partial<Pick<Settings, "windows_enabled" | "dingtalk_enabled" | "notify_time">>,
  ) {
    if (inFlight.current) return;
    const applyTime = changes.notify_time !== undefined;
    if (applyTime && (!timeChanged || !timeValid)) return;
    inFlight.current = true;
    setBusy(true);
    setErrorScope(applyTime ? "time" : changes.windows_enabled !== undefined ? "windows" : "dingtalk");
    setError("");
    setPendingAction(
      applyTime ? "apply-time" : changes.windows_enabled !== undefined ? "windows_enabled" : "dingtalk_enabled",
    );
    if (applyTime) setApplyingTime(true);
    try {
      const next = await api<Settings>(`${root}/settings`, {
        method: "PUT",
        revision: current.revision,
        body: jsonBody(changes),
      });
      client.setQueryData(["notifications", "settings"], next);
      setDraft(
        (value) =>
          value && {
            ...value,
            windows_enabled: next.windows_enabled,
            dingtalk_enabled: next.dingtalk_enabled,
            revision: next.revision,
          },
      );
      if (applyTime) setTimeDraft(undefined);
      onPreferenceSaved?.();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "设置保存失败，请重试。");
      await refreshConflict(cause);
    } finally {
      inFlight.current = false;
      setBusy(false);
      setApplyingTime(false);
      setPendingAction("");
    }
  }
  return (
    <div className="notification-settings">
      {!settings.data?.worker_available && <p role="alert">通知后台未运行，请启动原生桌面工作台。</p>}
      <form id={formId} onSubmit={(event) => void save(event)}>
        <div className="notification-schedule">
          <label htmlFor={`${formId}-time`}>每天提醒时间</label>
          <div className="notification-time-control">
            <input
              id={`${formId}-time`}
              aria-label="每天提醒时间"
              type="time"
              value={reminderTime}
              aria-invalid={!timeValid || undefined}
              disabled={busy}
              onChange={(e) => setTimeDraft(e.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter") event.preventDefault();
              }}
            />
            {timeChanged && (
              <button
                type="button"
                className="notification-time-apply"
                aria-label={applyingTime ? "应用中" : "应用"}
                disabled={busy || !timeValid}
                aria-busy={applyingTime}
                onClick={() => void savePreference({ notify_time: reminderTime })}
              >
                应用
              </button>
            )}
          </div>
        </div>
        <p className="notification-policy">截止前一天、当天及逾期每天提醒，驻留托盘时发送，当日漏发会补发</p>
        {error && errorScope === "time" && (
          <p className="notification-feedback" role="alert">
            {error}
          </p>
        )}
        <section className="notification-channel notification-channel-windows" aria-label="Windows 通知设置">
          <div className="notification-channel-heading">
            <strong>Windows 通知</strong>
            <div className="notification-channel-actions">
              {windowsTest && !testStatus.isError && test?.state !== "failed" && (
                <span
                  className={`notification-test-result${test?.state === "sent" ? " notification-test-success" : ""}`}
                  role="status"
                >
                  {test?.state === "sent" && <CheckCircle2 aria-hidden="true" />}
                  <span>{test ? stateLabel(test) : "等待发送"}</span>
                </span>
              )}
              <button
                type="button"
                className="notification-test"
                aria-label="发送测试通知"
                aria-busy={pendingAction === "windows"}
                disabled={busy || !settings.data?.worker_available || !current.windows_enabled}
                onClick={() => void send("windows")}
              >
                发送测试
              </button>
              <PreferenceToggle
                label="Windows 通知"
                checked={current.windows_enabled}
                busy={pendingAction === "windows_enabled"}
                disabled={busy}
                onChange={(enabled) => void savePreference({ windows_enabled: enabled })}
              />
            </div>
          </div>
          {error && errorScope === "windows" && (
            <p className="notification-feedback" role="alert">
              {error}
            </p>
          )}
          {windowsTest && testStatus.isError && (
            <p className="notification-feedback" role="alert">
              无法读取测试结果。
              <button type="button" className="notification-test" onClick={() => void testStatus.refetch()}>
                重试
              </button>
            </p>
          )}
          {windowsTest && test?.state === "failed" && (
            <p className="notification-feedback" role="alert">
              {stateLabel(test)}
              {test.error ? `：${test.error}` : ""}
            </p>
          )}
        </section>
        <section className="notification-channel" aria-label="钉钉通知设置">
          <div className="notification-channel-heading">
            <strong>钉钉通知</strong>
            <div className="notification-channel-actions">
              <PreferenceToggle
                label="钉钉通知"
                checked={current.dingtalk_enabled}
                busy={pendingAction === "dingtalk_enabled"}
                disabled={busy}
                onChange={(enabled) => void savePreference({ dingtalk_enabled: enabled })}
              />
            </div>
          </div>
          <p className="notification-policy">机器人应用需开通 qyapi_robot_sendmsg、qyapi_get_member_by_mobile 权限</p>
          <fieldset
            className="notification-credentials"
            aria-label="钉钉应用机器人"
            disabled={credentialsDisabled}
            inert={!current.dingtalk_enabled}
          >
            <label>
              Client ID
              <input
                disabled={credentialsDisabled}
                autoComplete="off"
                maxLength={256}
                value={current.client_id}
                onChange={(e) => change("client_id", e.target.value)}
              />
            </label>
            <div className="notification-secret-field">
              <label htmlFor={`${formId}-secret`}>Client Secret</label>
              <div className="notification-secret-input">
                <input
                  id={`${formId}-secret`}
                  className={savedSecretAvailable ? "notification-secret-saved" : undefined}
                  disabled={credentialsDisabled}
                  type={secretVisible ? "text" : "password"}
                  autoComplete="new-password"
                  autoCapitalize="none"
                  spellCheck={false}
                  maxLength={2048}
                  placeholder={savedSecretAvailable ? "••••••••" : "填写应用密钥"}
                  value={current.client_secret}
                  onChange={(e) => change("client_secret", e.target.value)}
                />
                <button
                  type="button"
                  className="icon-button"
                  disabled={credentialsDisabled || !current.client_secret}
                  aria-label={secretVisible ? "隐藏 Client Secret" : "显示 Client Secret"}
                  title={secretVisible ? "隐藏 Client Secret" : "显示 Client Secret"}
                  aria-pressed={secretVisible}
                  aria-controls={`${formId}-secret`}
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => setSecretVisible(!secretVisible)}
                >
                  {secretVisible ? <EyeOff size={17} aria-hidden="true" /> : <Eye size={17} aria-hidden="true" />}
                </button>
              </div>
            </div>
            <label>
              RobotCode
              <input
                disabled={credentialsDisabled}
                autoComplete="off"
                maxLength={256}
                value={current.robot_code}
                onChange={(e) => change("robot_code", e.target.value)}
              />
            </label>
            <label>
              接收手机号
              <input
                disabled={credentialsDisabled}
                type="tel"
                autoComplete="off"
                maxLength={32}
                placeholder={
                  settings.data?.phone_unavailable
                    ? "手机号无法解密，请重新填写"
                    : settings.data?.user_id
                      ? "已绑定，填写手机号可补全或更换"
                      : "填写接收手机号"
                }
                value={current.phone}
                onChange={(e) => change("phone", e.target.value)}
              />
            </label>
          </fieldset>
          <div className="notification-config-actions">
            <div
              className={`notification-config-status notification-test-result${dingPassed ? " notification-test-success" : ""}`}
              role={dingFeedbackError ? "alert" : "status"}
            >
              {current.dingtalk_enabled && dingPassed && <CheckCircle2 size={14} aria-hidden="true" />}
              <span>{dingFeedback}</span>
              {current.dingtalk_enabled && dingTestId !== undefined && dingStatus.isError && (
                <button type="button" className="notification-test" onClick={() => void dingStatus.refetch()}>
                  重试
                </button>
              )}
            </div>
            <div className="notification-config-buttons">
              <button
                type="button"
                className="button"
                aria-label="发送测试消息"
                aria-busy={pendingAction === "dingtalk" || dingPending}
                disabled={
                  busy || dingPending || !settings.data?.worker_available || !current.dingtalk_enabled || !completeDing
                }
                onClick={() => void send("dingtalk")}
              >
                发送测试消息
              </button>
              <button
                type="submit"
                className="button primary"
                aria-label="保存"
                aria-busy={pendingAction === "save-dingtalk"}
                disabled={busy || !current.dingtalk_enabled || !dirtyDing || !dingPassed}
                title={
                  !current.dingtalk_enabled
                    ? "请先开启钉钉通知"
                    : !dingPassed
                      ? "测试通过后即可保存"
                      : !dirtyDing
                        ? "配置未修改"
                        : undefined
                }
              >
                保存
              </button>
            </div>
          </div>
          {error && errorScope === "dingtalk" && (
            <p className="notification-feedback" role="alert">
              {error}
            </p>
          )}
        </section>
      </form>
      {error && errorScope === "history" && (
        <p className="notification-feedback" role="alert">
          {error}
        </p>
      )}
      {!windowsTest && testId !== dingTestId && !test?.draft_test && testStatus.isError && (
        <p role="alert">
          无法读取测试结果。
          <button type="button" className="button" onClick={() => void testStatus.refetch()}>
            重试
          </button>
        </p>
      )}
      {!windowsTest && testId && testId !== dingTestId && !test?.draft_test && !testStatus.isError && (
        <p className="notification-feedback" role={test?.state === "failed" ? "alert" : "status"}>
          {test ? stateLabel(test) : "等待发送"}
          {test?.error ? `：${test.error}` : ""}
        </p>
      )}
      <details className="notification-history">
        <summary>
          最近发送记录
          {history.data && !history.isError && (
            <span className="notification-history-count"> · {history.data.length} 条</span>
          )}
        </summary>
        {history.isError ? (
          <p role="alert">
            无法读取发送记录。
            <button className="button" onClick={() => void history.refetch()}>
              重试
            </button>
          </p>
        ) : history.isPending ? (
          <p className="muted" role="status">
            正在读取发送记录…
          </p>
        ) : !history.data?.length ? (
          <p className="muted">暂无发送记录</p>
        ) : (
          <div className="notification-history-scroll" role="region" aria-label="最近发送记录列表" tabIndex={0}>
            <ul>
              {history.data.map((d) => {
                const time = deliveryTime(d.updated_at);
                return (
                  <li key={d.id}>
                    <div className="notification-history-top">
                      <strong title={d.title}>{d.title}</strong>
                      <div className="notification-history-actions">
                        <span className={`badge ${deliveryTone(d.state)}`}>{stateLabel(d)}</span>
                        {d.state === "failed" && !d.draft_test && (
                          <button
                            className="button"
                            disabled={busy || (d.channel === "dingtalk" && dirty) || !settings.data?.worker_available}
                            onClick={() => void send(d.channel, d.id)}
                          >
                            重试
                          </button>
                        )}
                      </div>
                    </div>
                    <div className="notification-history-meta">
                      <span>{d.channel === "windows" ? "Windows" : "钉钉"}</span>
                      {time && (
                        <>
                          <span aria-hidden="true">·</span>
                          <time dateTime={time.iso} title={`最近处理时间：${time.full}`}>
                            {time.label}
                          </time>
                        </>
                      )}
                    </div>
                    {d.state === "failed" && d.error && <small className="notification-history-error">{d.error}</small>}
                  </li>
                );
              })}
            </ul>
          </div>
        )}
      </details>
    </div>
  );
}
