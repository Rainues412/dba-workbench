import { type FormEvent, useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "react-router-dom";
import {
  ArrowUpRight,
  Bell,
  BookOpenText,
  Check,
  Database,
  Info,
  Keyboard,
  Monitor,
  Power,
  Settings,
  X,
} from "lucide-react";
import { api, VAULT_LOCKED_EVENT } from "../api/client";
import { savePreference, usePreference, type Preference } from "../preferences";
import { MIN_VAULT_MASTER_PASSWORD_LENGTH } from "../vault/masterPassword";
import { desktopVaultApi, useDesktopVaultUnlocked } from "../vault/desktopVault";
import { AppDialog } from "./AppDialog";
import { desktopSettingsApi, useDesktopSettings, type DesktopChanges, type BrowserChoice } from "../desktopSettings";
import { VaultBackupRestore } from "./VaultBackupRestore";
import { NotificationSettings } from "./NotificationSettings";
import { PreferenceToggle as Toggle } from "./PreferenceToggle";

const sections = [
  ["appearance", "外观与阅读", Monitor, "字号 字体 动画 行号 换行 密度 导航栏位置 菜单 侧栏 左 右 顶部 底部"],
  ["workspace", "工作区", BookOpenText, "脚本 置顶 文档 信息"],
  ["window", "窗口与启动", Power, "开机 自启 静默 窗口 关闭 最小化 托盘 浏览器 独立访问"],
  ["notifications", "通知", Bell, "任务 提醒 Windows 钉钉 机器人 消息"],
  ["security", "密码库安全", Database, "密码 保险箱 主密码 解锁 锁定 安全 数据位置 备份 恢复 导入"],
  ["shortcuts", "快捷键", Keyboard, "按键 搜索 保存 打开"],
  ["about", "关于", Info, "版本 内容"],
] as const;
const shortcuts = [
  ["快捷操作", "Ctrl Shift P"],
  ["打开设置", "Ctrl ,"],
  ["全局搜索", "Ctrl K"],
  ["保存脚本", "Ctrl S"],
  ["代码内查找", "Ctrl F"],
  ["下一个匹配", "Enter"],
  ["上一个匹配", "Shift Enter"],
  ["脚本列表移动", "↑ / ↓"],
  ["打开脚本详情", "Ctrl Enter"],
  ["退出专注 / 关闭查找", "Esc"],
];
type Section = (typeof sections)[number][0];

export function WorkbenchSettings({ desktop, onClose }: { desktop: boolean; onClose: () => void }) {
  const navigate = useNavigate();
  const search = useRef<HTMLInputElement>(null);
  const [section, setSection] = useState<Section>("appearance");
  const [query, setQuery] = useState("");
  const [savedAt, setSavedAt] = useState(0);
  const [savedMessage, setSavedMessage] = useState("已保存");
  const [error, setError] = useState("");
  const [errorTarget, setErrorTarget] = useState("");
  const [autoBusy, setAutoBusy] = useState(false);
  const [changing, setChanging] = useState(false);
  const [passwordBusy, setPasswordBusy] = useState(false);
  const [windowBusy, setWindowBusy] = useState(false);
  const [windowTarget, setWindowTarget] = useState("");
  const [browserPending, setBrowserPending] = useState<"pick" | "open" | null>(null);
  const browserBusy = browserPending !== null;
  const [extraBrowser, setExtraBrowser] = useState<BrowserChoice | null>(null);
  const visible = sections.filter(
    ([id, label, , terms]) =>
      (desktop || id !== "window") && (!query.trim() || `${label} ${terms}`.includes(query.trim())),
  );
  const active = query.trim() ? visible[0]?.[0] : section;
  const client = useQueryClient();
  const windowSettings = useDesktopSettings(desktop && active === "window");
  const browsers = useQuery({
    queryKey: ["desktop", "browsers"],
    queryFn: desktopSettingsApi.browsers,
    enabled: desktop && active === "window" && Boolean(windowSettings.data?.supports_browser_mode),
  });
  const browserChoices = [...(browsers.data ?? [{ name: "系统默认浏览器", path: "" }])];
  if (extraBrowser && !browserChoices.some((browser) => browser.path === extraBrowser.path))
    browserChoices.push(extraBrowser);
  if (
    windowSettings.data?.browser_path &&
    !browserChoices.some((browser) => browser.path === windowSettings.data?.browser_path)
  )
    browserChoices.push({ name: "已选择的浏览器", path: windowSettings.data.browser_path });
  const unlocked = useDesktopVaultUnlocked();
  const auto = useQuery({
    queryKey: ["vault", "auto-status"],
    queryFn: ({ signal }) => desktopVaultApi.autoStatus(signal),
    enabled: desktop && active === "security",
  });
  const diagnostics = useQuery({
    queryKey: ["vault", "diagnostics"],
    queryFn: desktopVaultApi.diagnostics,
    enabled: desktop && active === "security",
  });
  const stats = useQuery({
    queryKey: ["dashboard", "stats"],
    queryFn: () => api<{ script_count: number; article_count: number }>("/api/dashboard/stats"),
    enabled: active === "about",
  });

  useEffect(() => {
    if (!savedAt) return;
    const timer = window.setTimeout(() => setSavedAt(0), 1800);
    return () => window.clearTimeout(timer);
  }, [savedAt]);

  function markSaved(message = "已保存") {
    setError("");
    setSavedMessage(message);
    setSavedAt(Date.now());
  }
  function feedback(target: string) {
    return error && errorTarget === target ? (
      <p className="settings-error" role="alert">
        {error}
      </p>
    ) : null;
  }
  function update(key: Preference, value: string) {
    setErrorTarget(key);
    try {
      savePreference(key, value);
      markSaved();
    } catch {
      setSavedAt(0);
      setError("无法保存偏好，请检查本地存储后重试。");
    }
  }
  async function saveWindow(changes: DesktopChanges) {
    if (!windowSettings.data || windowBusy) return;
    const target = Object.keys(changes)[0];
    setWindowTarget(target);
    setErrorTarget(target);
    setWindowBusy(true);
    setError("");
    setSavedAt(0);
    try {
      client.setQueryData(
        ["desktop", "settings"],
        await desktopSettingsApi.update(changes, windowSettings.data.revision),
      );
      markSaved();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "窗口与启动设置保存失败。");
      void windowSettings.refetch();
    } finally {
      setWindowBusy(false);
      setWindowTarget("");
    }
  }
  function updateWindow(name: "auto_start" | "silent_start" | "close_to_tray", enabled: boolean) {
    return saveWindow({ [name]: enabled });
  }
  async function browserAction(action: "pick" | "open") {
    if (browserBusy || windowBusy) return;
    setBrowserPending(action);
    setErrorTarget("browser");
    setError("");
    try {
      if (action === "pick") {
        const picked = await desktopSettingsApi.pickBrowser();
        if (picked) {
          setExtraBrowser(picked);
          await saveWindow({ browser_path: picked.path });
        }
      } else {
        await desktopSettingsApi.openBrowser();
        markSaved("工作台已打开");
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "浏览器操作失败，请重试。");
    } finally {
      setBrowserPending(null);
    }
  }
  async function setAutoUnlock(enabled: boolean) {
    setAutoBusy(true);
    setErrorTarget("auto-unlock");
    setError("");
    try {
      client.setQueryData(["vault", "auto-status"], await desktopVaultApi.setAutoUnlock(enabled));
      markSaved();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "自动解锁设置保存失败。");
    } finally {
      setAutoBusy(false);
    }
  }
  async function changePassword(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setErrorTarget("password");
    const data = new FormData(event.currentTarget);
    const next = String(data.get("new_password") ?? "");
    if (Array.from(next).length < MIN_VAULT_MASTER_PASSWORD_LENGTH) {
      setError(`新主密码至少 ${MIN_VAULT_MASTER_PASSWORD_LENGTH} 位。`);
      return;
    }
    if (next !== data.get("confirm_password")) {
      setError("两次输入的新主密码不一致。");
      return;
    }
    setPasswordBusy(true);
    setError("");
    try {
      await desktopVaultApi.changePassword(String(data.get("current_password") ?? ""), next);
      window.dispatchEvent(new Event(VAULT_LOCKED_EVENT));
      await Promise.all([
        client.invalidateQueries({ queryKey: ["vault", "profile"] }),
        client.invalidateQueries({ queryKey: ["vault", "auto-status"] }),
      ]);
      setChanging(false);
      markSaved();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "主密码修改失败。");
    } finally {
      setPasswordBusy(false);
    }
  }

  return (
    <AppDialog
      className="workbench-settings"
      labelledBy="workbench-settings-title"
      onClose={onClose}
      initialFocus={search}
    >
      <header>
        <h2 id="workbench-settings-title">
          <Settings />
          设置
        </h2>
        <button type="button" aria-label="关闭设置" onClick={onClose}>
          <X />
        </button>
      </header>
      <div className="preferences-layout">
        <nav aria-label="设置分类">
          <input
            ref={search}
            type="search"
            aria-label="搜索设置"
            placeholder="搜索设置"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
          />
          {visible.map(([id, label, Icon]) => (
            <button
              type="button"
              key={id}
              aria-current={id === active ? "page" : undefined}
              onClick={() => {
                setSection(id);
                setQuery("");
                setError("");
              }}
            >
              <Icon />
              {label}
            </button>
          ))}
        </nav>
        <section className="preferences-content" key={active}>
          {!active && <p role="status">没有匹配的设置。</p>}
          {active === "appearance" && (
            <>
              <h3>外观与阅读</h3>
              <SelectPreference
                label="界面密度"
                name="density"
                options={[
                  ["compact", "紧凑"],
                  ["comfortable", "舒适"],
                ]}
                onUpdate={update}
                error={errorTarget === "density" ? error : ""}
              />
              <SelectPreference
                label="导航栏位置"
                name="navigation"
                options={[
                  ["left", "左侧"],
                  ["right", "右侧"],
                  ["top", "顶部"],
                  ["bottom", "底部"],
                ]}
                onUpdate={update}
                error={errorTarget === "navigation" ? error : ""}
              />
              <SelectPreference
                label="代码字号"
                name="codeSize"
                options={[
                  ["0", "默认 14 px"],
                  ...[12, 13, 14, 15, 16, 17, 18].map((size) => [String(size), `${size} px`] as const),
                ]}
                onUpdate={update}
                error={errorTarget === "codeSize" ? error : ""}
              />
              <TogglePreference
                label="代码自动换行"
                name="codeWrap"
                onUpdate={update}
                error={errorTarget === "codeWrap" ? error : ""}
              />
              <TogglePreference
                label="显示代码行号"
                name="lineNumbers"
                onUpdate={update}
                error={errorTarget === "lineNumbers" ? error : ""}
              />
              <TogglePreference
                label="减少动态效果"
                name="reduceMotion"
                onUpdate={update}
                error={errorTarget === "reduceMotion" ? error : ""}
              />
            </>
          )}
          {active === "workspace" && (
            <>
              <h3>工作区</h3>
              <TogglePreference
                label="常用脚本自动置顶"
                detail="近 30 天使用至少 3 次，最多 5 个。"
                name="autoPinScripts"
                onUpdate={update}
                error={errorTarget === "autoPinScripts" ? error : ""}
              />
              <TogglePreference
                label="显示文档信息"
                name="showDocumentInfo"
                onUpdate={update}
                error={errorTarget === "showDocumentInfo" ? error : ""}
              />
            </>
          )}
          {active === "window" && (
            <>
              <h3>窗口与启动</h3>
              {windowSettings.isPending && <p role="status">正在读取窗口与启动设置…</p>}
              {windowSettings.isError && (
                <p role="alert">
                  无法读取窗口与启动设置。
                  <button type="button" className="button" onClick={() => void windowSettings.refetch()}>
                    重新读取
                  </button>
                </p>
              )}
              {windowSettings.data && (
                <>
                  {(
                    [
                      [
                        "auto_start",
                        "开机自启",
                        windowSettings.data.startup_conflict
                          ? "启动项指向其他位置，请先在 Windows 中核对。"
                          : "登录当前 Windows 账户后自动运行。",
                      ],
                      ["silent_start", "静默启动", "启动时仅显示托盘图标，可从托盘或再次打开软件显示窗口。"],
                      [
                        "close_to_tray",
                        "关闭时最小化到托盘",
                        windowSettings.data.native_window
                          ? "开启后，关闭窗口仍在后台运行；关闭此选项后将退出软件。"
                          : "此选项需要使用桌面窗口；浏览器模式请从托盘退出软件。",
                      ],
                    ] as const
                  ).map(([name, label, detail]) => (
                    <div className="settings-operation" key={name}>
                      <label className="preference-row" aria-busy={windowBusy && windowTarget === name}>
                        <span>
                          <strong>{label}</strong>
                          <small>{detail}</small>
                        </span>
                        <Toggle
                          label={label}
                          checked={windowSettings.data[name]}
                          busy={windowBusy && windowTarget === name}
                          disabled={
                            windowBusy ||
                            windowSettings.isFetching ||
                            (name === "auto_start" && windowSettings.data.startup_conflict) ||
                            (name === "close_to_tray" && !windowSettings.data.native_window)
                          }
                          onChange={(enabled) => void updateWindow(name, enabled)}
                        />
                      </label>
                      {feedback(name)}
                    </div>
                  ))}
                  {windowSettings.data.supports_browser_mode && (
                    <section className="browser-access-settings" aria-label="浏览器访问设置">
                      <label className="preference-row">
                        <span>
                          <strong>浏览器访问</strong>
                          <small>开启后，下次启动使用浏览器。</small>
                        </span>
                        <Toggle
                          label="浏览器访问"
                          checked={Boolean(windowSettings.data.browser_enabled)}
                          busy={windowBusy && windowTarget === "browser_enabled"}
                          disabled={windowBusy || browserBusy || windowSettings.isFetching}
                          onChange={(enabled) => void saveWindow({ browser_enabled: enabled })}
                        />
                      </label>
                      {feedback("browser_enabled")}
                      {windowSettings.data.browser_error && (
                        <p className="browser-access-feedback" role="alert">
                          {windowSettings.data.browser_error}
                        </p>
                      )}
                      {windowSettings.data.browser_enabled && (
                        <>
                          <div className="preference-row browser-choice-row">
                            <label htmlFor="workbench-browser">浏览器</label>
                            <div className="browser-choice-controls">
                              <select
                                id="workbench-browser"
                                aria-label="打开工作台的浏览器"
                                title={windowSettings.data.browser_path || "系统默认浏览器"}
                                value={windowSettings.data.browser_path ?? ""}
                                disabled={windowBusy || browserBusy}
                                onChange={(event) =>
                                  event.target.value === "__pick_browser__"
                                    ? void browserAction("pick")
                                    : void saveWindow({ browser_path: event.target.value })
                                }
                              >
                                {browserChoices.map((browser) => (
                                  <option key={browser.path} value={browser.path}>
                                    {browser.path ? browser.name : "系统默认"}
                                  </option>
                                ))}
                                <option value="__pick_browser__">其他浏览器…</option>
                              </select>
                              <button
                                type="button"
                                className="button browser-open-button"
                                aria-label={browserPending === "open" ? "正在打开…" : "打开工作台"}
                                aria-busy={browserPending === "open"}
                                disabled={windowBusy || browserBusy}
                                onClick={() => void browserAction("open")}
                              >
                                打开工作台
                                <ArrowUpRight aria-hidden="true" />
                              </button>
                            </div>
                          </div>
                          {feedback("browser_path")}
                          {browsers.isError && (
                            <p role="alert">
                              无法读取浏览器列表。
                              <button type="button" className="button" onClick={() => void browsers.refetch()}>
                                重试
                              </button>
                            </p>
                          )}
                        </>
                      )}
                      {feedback("browser")}
                    </section>
                  )}
                </>
              )}
            </>
          )}
          {active === "notifications" && (
            <>
              <h3>通知</h3>
              <NotificationSettings onPreferenceSaved={markSaved} />
            </>
          )}
          {active === "security" && (
            <>
              <h3>密码库安全</h3>
              {desktop && (
                <>
                  <label className="preference-row">
                    <span>
                      <strong>在这台电脑上自动解锁</strong>
                      <small>使用此 Windows 账户的人可自动访问保险箱。</small>
                      {!unlocked && !auto.data?.enabled && <small>请先使用主密码解锁，再开启此选项。</small>}
                      {auto.isError && <small role="alert">无法读取本机自动解锁设置。</small>}
                    </span>
                    <Toggle
                      label="在这台电脑上自动解锁"
                      checked={Boolean(auto.data?.enabled)}
                      busy={autoBusy}
                      disabled={autoBusy || !auto.data?.available || (!unlocked && !auto.data?.enabled)}
                      onChange={(enabled) => void setAutoUnlock(enabled)}
                    />
                  </label>
                  {feedback("auto-unlock")}
                  <SelectPreference
                    label="闲置时自动锁定"
                    detail="锁定后需输入主密码。"
                    name="idleMinutes"
                    options={[
                      ["0", "不自动锁定"],
                      ["15", "15 分钟"],
                      ["30", "30 分钟"],
                      ["120", "2 小时"],
                    ]}
                    onUpdate={update}
                    error={errorTarget === "idleMinutes" ? error : ""}
                  />
                  <div className="preference-row">
                    <strong>修改主密码</strong>
                    <button
                      type="button"
                      className="button"
                      onClick={() => {
                        setChanging((value) => !value);
                        setError("");
                      }}
                    >
                      {changing ? "取消修改" : "修改"}
                    </button>
                  </div>
                  {changing && (
                    <form className="stack settings-password-form" onSubmit={changePassword}>
                      <label>
                        当前主密码
                        <input
                          autoFocus
                          name="current_password"
                          type="password"
                          autoComplete="current-password"
                          minLength={MIN_VAULT_MASTER_PASSWORD_LENGTH}
                          maxLength={256}
                          required
                        />
                      </label>
                      <label>
                        新主密码
                        <input
                          name="new_password"
                          type="password"
                          autoComplete="new-password"
                          minLength={MIN_VAULT_MASTER_PASSWORD_LENGTH}
                          maxLength={256}
                          placeholder={`至少 ${MIN_VAULT_MASTER_PASSWORD_LENGTH} 位`}
                          required
                        />
                      </label>
                      <label>
                        确认新主密码
                        <input
                          name="confirm_password"
                          type="password"
                          autoComplete="new-password"
                          minLength={MIN_VAULT_MASTER_PASSWORD_LENGTH}
                          maxLength={256}
                          required
                        />
                      </label>
                      <button type="submit" className="button primary" aria-busy={passwordBusy} disabled={passwordBusy}>
                        保存新主密码
                      </button>
                      {feedback("password")}
                    </form>
                  )}
                </>
              )}
              <VaultBackupRestore
                desktop={desktop}
                onSuccess={markSaved}
                onOpenVault={() => {
                  onClose();
                  void navigate("/vault");
                }}
              />
              {desktop && (
                <section className="vault-data-directory">
                  <h4>数据目录</h4>
                  {diagnostics.isLoading && <p>正在读取数据目录…</p>}
                  {diagnostics.data && <p>{diagnostics.data.database_path.replace(/[^\\/]+$/, "")}</p>}
                  {diagnostics.error && <p role="alert">无法读取数据目录。</p>}
                </section>
              )}
            </>
          )}
          {active === "shortcuts" && (
            <>
              <h3>快捷键</h3>
              {shortcuts.map(([label, key]) => (
                <div className="preference-row" key={label}>
                  <strong>{label}</strong>
                  <kbd>{key}</kbd>
                </div>
              ))}
            </>
          )}
          {active === "about" && (
            <>
              <div className="product-identity">
                <div className="product-icon">
                  <Database />
                </div>
                <div>
                  <h3>DBA 工作台</h3>
                  <span>本地数据库工作空间</span>
                </div>
              </div>
              <dl className="product-facts">
                <div>
                  <dt>版本</dt>
                  <dd>{import.meta.env.VITE_APP_VERSION || "开发版"}</dd>
                </div>
                <div>
                  <dt>内容</dt>
                  <dd>
                    {stats.data
                      ? `${stats.data.script_count} 个脚本 · ${stats.data.article_count} 篇文章`
                      : stats.isError
                        ? "暂时无法读取"
                        : "正在读取…"}
                  </dd>
                </div>
                <div>
                  <dt>数据保护</dt>
                  <dd>服务仅供本机访问；保险箱凭据加密保存，解锁后查看。</dd>
                </div>
              </dl>
            </>
          )}
        </section>
      </div>
      {savedAt > 0 && (
        <div className="settings-toast" role="status">
          <Check aria-hidden="true" />
          {savedMessage}
        </div>
      )}
      <footer>
        <button type="button" className="button" onClick={onClose}>
          完成
        </button>
      </footer>
    </AppDialog>
  );
}

type PreferenceProps = {
  label: string;
  detail?: string;
  name: Preference;
  error?: string;
  onUpdate: (name: Preference, value: string) => void;
};

function SelectPreference({
  label,
  detail,
  name,
  onUpdate,
  options,
  error,
}: PreferenceProps & { options: readonly (readonly [string, string])[] }) {
  const value = usePreference(name);
  return (
    <div className="settings-operation">
      <label className="preference-row">
        <span>
          <strong>{label}</strong>
          {detail && <small>{detail}</small>}
        </span>
        <select aria-label={label} value={value} onChange={(event) => onUpdate(name, event.target.value)}>
          {options.map(([key, title]) => (
            <option key={key} value={key}>
              {title}
            </option>
          ))}
        </select>
      </label>
      {error && (
        <p className="settings-error" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

function TogglePreference({ label, detail, name, onUpdate, error }: PreferenceProps) {
  const value = usePreference(name);
  return (
    <div className="settings-operation">
      <label className="preference-row">
        <span>
          <strong>{label}</strong>
          {detail && <small>{detail}</small>}
        </span>
        <Toggle label={label} checked={value === "true"} onChange={(checked) => onUpdate(name, String(checked))} />
      </label>
      {error && (
        <p className="settings-error" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
