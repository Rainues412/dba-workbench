"""Device preferences and current-user Windows login startup registration."""
from __future__ import annotations

import hashlib
import json
import logging
import os
import subprocess
import threading
from pathlib import Path

from fastapi import HTTPException

RUN_KEY = r"Software\Microsoft\Windows\CurrentVersion\Run"
APPROVAL_KEY = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
APPROVAL_ENABLED = b"\x02" + bytes(11)
DEFAULTS = {"silent_start": False, "close_to_tray": True, "browser_enabled": False, "browser_path": ""}


def startup_disabled(approval: bytes | None) -> bool:
    if approval is None:
        return False
    if approval[0] in (2, 6):
        return False
    if approval[0] in (3, 7):
        return True
    return any(approval[4:])


class WindowsStartup:
    def __init__(self, name: str, command: list[str]):
        self.name = name
        self.command = subprocess.list2cmdline(command)

    def read(self) -> str | None:
        import winreg

        try:
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, RUN_KEY) as key:
                value, kind = winreg.QueryValueEx(key, self.name)
                if kind != winreg.REG_SZ:
                    raise OSError("工作台启动项格式不正确。")
                return value
        except FileNotFoundError:
            return None

    def approval(self) -> bytes | None:
        import winreg

        try:
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, APPROVAL_KEY) as key:
                value, kind = winreg.QueryValueEx(key, self.name)
                if kind != winreg.REG_BINARY or len(value) != 12:
                    raise OSError("Windows 自启状态格式不正确，请在启动应用中核对。")
                return value
        except FileNotFoundError:
            return None

    def restore(self, registration: str | None, approval: bytes | None) -> None:
        import winreg

        for path, kind, value in ((RUN_KEY, winreg.REG_SZ, registration), (APPROVAL_KEY, winreg.REG_BINARY, approval)):
            try:
                key = winreg.OpenKey(winreg.HKEY_CURRENT_USER, path, access=winreg.KEY_SET_VALUE) if value is None else winreg.CreateKeyEx(winreg.HKEY_CURRENT_USER, path, access=winreg.KEY_SET_VALUE)
                with key:
                    if value is None:
                        winreg.DeleteValue(key, self.name)
                    else:
                        winreg.SetValueEx(key, self.name, 0, kind, value)
            except FileNotFoundError:
                if value is not None:
                    raise
        if self.read() != registration or self.approval() != approval:
            raise OSError("无法确认工作台启动项已保存。")

    def write(self, value: str | None) -> None:
        before = self.read(), self.approval()
        try:
            self.restore(value, APPROVAL_ENABLED if value is not None else None)
        except OSError as error:
            try:
                self.restore(*before)
            except OSError:
                raise OSError("自启设置保存及恢复失败，请在 Windows 启动应用中核对。") from error
            raise


class DesktopSettings:
    def __init__(self, path: Path, startup: WindowsStartup):
        self.path = path
        self.startup = startup
        self.native_window = False
        self._lock = threading.RLock()
        self.selected_browsers: set[str] = set()

    def options(self) -> dict:
        try:
            value = json.loads(self.path.read_text(encoding="utf-8"))
        except FileNotFoundError:
            return DEFAULTS.copy()
        if not isinstance(value, dict) or set(value) - set(DEFAULTS) or any(
            type(v) is not (str if key == "browser_path" else bool) for key, v in value.items()
        ):
            raise ValueError("窗口与启动设置格式不正确。")
        return {**DEFAULTS, **value}

    def read(self) -> dict:
        with self._lock:
            options = self.options()
            registered = self.startup.read()
            approval = self.startup.approval()
            digest = hashlib.sha256(json.dumps([options, registered, self.startup.command, approval.hex() if approval is not None else None], sort_keys=True).encode()).hexdigest()
            return {
                **options,
                "auto_start": registered == self.startup.command and not startup_disabled(approval),
                "startup_conflict": registered is not None and registered != self.startup.command,
                "native_window": self.native_window,
                "revision": int(digest[:12], 16) + 1,
                "supports_browser_mode": bool(os.environ.get("DBA_BROWSER_COMPONENT_NATIVE_HOST")),
                "browser_component_ready": bool(os.environ.get("DBA_BROWSER_COMPONENT_NATIVE_HOST")),
                "browser_component_removable": bool(os.environ.get("DBA_BROWSER_COMPONENT_NATIVE_HOST")) and not os.environ.get("DBA_NATIVE_SOURCE_ROOT"),
                "browser_running": bool(os.environ.get("DBA_BROWSER_COMPONENT_NATIVE_HOST")),
                "browser_url": f"http://127.0.0.1:{os.environ.get('DBA_PORT', '8686')}/",
            }

    def close_to_tray(self) -> bool:
        try:
            return self.options()["close_to_tray"]
        except (OSError, ValueError):
            logging.exception("无法读取关闭偏好，保留关闭到托盘行为。")
            return True

    def update(self, changes: dict, revision: int) -> dict:
        with self._lock:
            before = self.read()
            if revision != before["revision"]:
                raise HTTPException(409, "设置已发生变化，请重新读取后再试。")
            if before["startup_conflict"] and "auto_start" in changes:
                raise HTTPException(409, "启动项指向其他位置，请先在 Windows 中核对该启动项。")
            enabled = changes.get("auto_start", before["auto_start"])
            if "close_to_tray" in changes and not self.native_window:
                raise HTTPException(409, "关闭到托盘需要使用桌面窗口。")
            options = {key: changes.get(key, before[key]) for key in DEFAULTS}
            if any(key in changes for key in ("browser_enabled", "browser_path")) and not os.environ.get("DBA_BROWSER_COMPONENT_NATIVE_HOST"):
                raise HTTPException(409, "浏览器访问由独立桌面宿主管理。")
            if "browser_path" in changes and changes["browser_path"]:
                from backend.browser_launch import discover_browsers
                permitted = {entry["path"] for entry in discover_browsers()} | self.selected_browsers | {before["browser_path"]}
                path = Path(changes["browser_path"])
                if str(path) not in permitted or not path.is_absolute() or not path.is_file() or path.suffix.lower() != ".exe":
                    raise HTTPException(422, "请从浏览器列表或文件选择窗口选择有效的浏览器程序。")
            old_registration = self.startup.read(), self.startup.approval()
            temporary = self.path.with_suffix(".tmp")
            self.path.parent.mkdir(parents=True, exist_ok=True)
            try:
                temporary.write_text(json.dumps(options, ensure_ascii=False), encoding="utf-8")
                if "auto_start" in changes:
                    self.startup.write(self.startup.command if enabled else None)
                os.replace(temporary, self.path)
            except OSError:
                if "auto_start" in changes:
                    self.startup.restore(*old_registration)
                raise
            finally:
                temporary.unlink(missing_ok=True)
            return self.read()


def startup_command(source: Path, executable: Path, *, compiled: bool, host: str = "") -> tuple[str, list[str]]:
    if compiled:
        return "DBAWorkbench", [str(executable.resolve()), "--on-logon"]
    root = source.resolve().parents[1]
    launcher = root / "tools" / "windows" / "launch_dba_workbench.py"
    pythonw = executable.with_name("pythonw.exe")
    command = [str(pythonw if pythonw.is_file() else executable), str(launcher)]
    if host:
        command.extend(["--desktop-host", host])
    command.append("--on-logon")
    identity = hashlib.sha256(str(root).casefold().encode()).hexdigest()[:12]
    return f"DBAWorkbench.Source.{identity}", command
