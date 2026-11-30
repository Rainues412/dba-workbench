"""Settings available only while the desktop entry point owns this server."""
import logging

from fastapi import APIRouter, Depends, Header, HTTPException, Request
from pydantic import BaseModel, ConfigDict, StrictBool, Field

from backend.concurrency import expected_revision
from backend.desktop_settings import DesktopSettings

router = APIRouter()


class DesktopChanges(BaseModel):
    model_config = ConfigDict(extra="forbid")
    auto_start: StrictBool | None = None
    silent_start: StrictBool | None = None
    close_to_tray: StrictBool | None = None
    browser_enabled: StrictBool | None = None
    browser_path: str | None = Field(default=None, max_length=4096)


def _settings(request: Request) -> DesktopSettings:
    value = getattr(request.app.state, "desktop_settings", None)
    if value is None:
        raise HTTPException(404, "窗口与启动设置由桌面工作台提供。")
    return value


@router.get("/settings")
def read_settings(settings: DesktopSettings = Depends(_settings)):
    try:
        return settings.read()
    except (OSError, ValueError):
        logging.exception("无法读取窗口与启动设置。")
        raise HTTPException(503, "无法读取窗口与启动设置，请检查本机权限后重试。")


@router.put("/settings")
def update_settings(changes: DesktopChanges, settings: DesktopSettings = Depends(_settings), if_match: str | None = Header(default=None)):
    revision = expected_revision(if_match)
    if any(value is None for value in changes.model_dump(exclude_unset=True).values()):
        raise HTTPException(422, "设置值不能为空。")
    try:
        return settings.update(changes.model_dump(exclude_unset=True), revision)
    except (OSError, ValueError):
        logging.exception("无法保存窗口与启动设置。")
        raise HTTPException(503, "设置保存失败，请检查本机权限并重新读取后重试。")


@router.get("/browsers")
def list_browsers(settings: DesktopSettings = Depends(_settings)):
    from backend.browser_launch import discover_browsers
    return discover_browsers()


@router.post("/browsers/pick")
def pick_browser(settings: DesktopSettings = Depends(_settings)):
    from pathlib import Path
    from backend.windows_dialog import pick_file
    path = pick_file("选择浏览器程序", "", "*.exe")
    if not path:
        return None
    selected = Path(path)
    if not selected.is_absolute() or not selected.is_file() or selected.suffix.lower() != ".exe":
        raise HTTPException(422, "请选择有效的浏览器程序。")
    settings.selected_browsers.add(str(selected))
    return {"name": selected.stem, "path": str(selected)}


@router.post("/browser/open", status_code=204)
def open_browser(request: Request, settings: DesktopSettings = Depends(_settings)):
    import os
    import subprocess
    import webbrowser
    from pathlib import Path
    from backend import auth
    if not settings.options()["browser_enabled"] or not os.environ.get("DBA_BROWSER_COMPONENT_NATIVE_HOST"):
        raise HTTPException(409, "请先开启独立浏览器访问。")
    url = f"http://127.0.0.1:{os.environ.get('DBA_PORT', '8686')}/#desktop={auth._desktop_token}"
    path = settings.options()["browser_path"]
    if path and Path(path).is_file():
        try:
            subprocess.Popen([path, url], creationflags=subprocess.CREATE_NO_WINDOW)
            return
        except OSError:
            pass
    webbrowser.open(url)
