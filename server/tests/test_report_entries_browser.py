"""Browser regressions for restored cross-module search and local scan import."""
from __future__ import annotations

import re

import pytest
from playwright.sync_api import expect, sync_playwright

from backend.config import Settings
from test_browser_smoke import _api_client, _edge, _login


@pytest.mark.browser
def test_global_search_opens_exact_record_in_each_module(live_server):
    records = [
        ("scripts", "title", "名称"),
        ("articles", "title", "标题"),
        ("resources", "name", "名称"),
        ("customers", "name", "客户名"),
    ]
    client, csrf = _api_client(live_server)
    ids = {}
    try:
        for module, field, _ in records:
            created = client.post(f"/api/{module}/", json={field: f"跨模块定位-{module}"}, headers={"X-CSRF-Token": csrf})
            created.raise_for_status()
            ids[module] = created.json()["id"]
        with sync_playwright() as playwright:
            browser = _edge(playwright)
            try:
                page = browser.new_page(viewport={"width": 1800, "height": 1000})
                page.set_default_timeout(10_000)
                _login(page, live_server)
                for module, _, label in records:
                    page.keyboard.press("Control+k")
                    search = page.get_by_role("combobox", name="跨模块搜索关键词")
                    expect(search).to_be_focused()
                    search.fill("跨模块定位")
                    results = page.get_by_role("listbox", name="全局搜索结果")
                    results.get_by_role("option", name=re.compile(f"跨模块定位-{module}")).click()
                    target = "preview" if module in {"articles", "scripts"} else "record"
                    page.wait_for_url(f"**/{module}?{target}={ids[module]}")
                    if target == "preview":
                        preview = page.get_by_role("complementary", name="记录预览")
                        expect(preview.get_by_role("heading", name=f"跨模块定位-{module}", exact=True)).to_be_visible()
                        expect(page.get_by_role("dialog")).to_have_count(0)
                        preview.get_by_role("button", name="关闭预览", exact=True).click()
                    else:
                        editor = page.get_by_role("dialog")
                        expect(editor.get_by_label(label, exact=True)).to_have_value(f"跨模块定位-{module}")
                        editor.get_by_role("button", name="关闭", exact=True).click()
                    page.wait_for_url(f"**/{module}")
                page.keyboard.press("Control+k")
                search = page.get_by_role("combobox", name="跨模块搜索关键词")
                search.press("Escape")
                expect(page.get_by_role("listbox", name="全局搜索结果")).not_to_be_visible()
                expect(search).not_to_be_focused()
            finally:
                browser.close()
    finally:
        client.close()


@pytest.mark.browser
def test_scan_disabled_by_default_reports_permission_error_without_writes(live_server, monkeypatch, tmp_path):
    from backend import local_capabilities

    monkeypatch.setattr(local_capabilities, "settings", Settings.from_env({}))
    source = tmp_path / "default-closed"
    source.mkdir()
    (source / "must-not-import.sql").write_text("SELECT 1;", encoding="utf-8")
    client, _ = _api_client(live_server)
    try:
        with sync_playwright() as playwright:
            browser = _edge(playwright)
            try:
                page = browser.new_page()
                page.set_default_timeout(10_000)
                _login(page, live_server)
                page.get_by_role("navigation", name="主导航").get_by_role("link", name="脚本库").click()
                page.get_by_role("button", name="目录批量导入").click()
                dialog = page.get_by_role("dialog", name="批量导入脚本", exact=True)
                expect(dialog.locator("details")).to_have_count(0)
                expect(dialog.get_by_text("支持格式与识别规则", exact=True)).to_be_visible()
                scan_button = dialog.locator("footer").get_by_role("button", name="扫描", exact=True)
                expect(scan_button).to_be_visible()
                dialog.get_by_role("textbox", name="扫描目录").fill(str(source))
                with page.expect_response(lambda response: "/api/scan/run" in response.url) as scanned:
                    dialog.get_by_role("button", name="扫描").click()
                assert scanned.value.status == 403
                expect(dialog.get_by_role("alert")).to_contain_text("可通过「选择目录」授权后重试")
                expect(dialog.get_by_role("button", name=re.compile("^导入所选"))).to_have_count(0)
                expect(dialog.get_by_role("button", name=re.compile("^关闭"))).to_have_count(1)
                assert client.get("/api/scripts/").json()["total"] == 0
                assert (source / "must-not-import.sql").read_text(encoding="utf-8") == "SELECT 1;"
            finally:
                browser.close()
    finally:
        client.close()


@pytest.mark.browser
@pytest.mark.parametrize("module,nav,kind,extension", [
    ("scripts", "脚本库", "脚本", ".sql"),
    ("articles", "知识库", "文档", ".md"),
    ("resources", "资源中心", "资源", ".zip"),
])
def test_allowed_directory_preview_imports_only_checked_current_module_files(
    live_server, monkeypatch, tmp_path, module, nav, kind, extension,
):
    from backend import local_capabilities

    source = tmp_path / "allowed" / "MySQL"
    source.mkdir(parents=True)
    included = source / f"selected-{module}{extension}"
    excluded = source / f"unchecked-{module}{extension}"
    unrelated = source / ("other-module.md" if module != "articles" else "other-module.sql")
    for path in (included, excluded, unrelated):
        path.write_text("test-only-index-content", encoding="utf-8")
    monkeypatch.setattr(local_capabilities, "settings", Settings.from_env({
        "DBA_LOCAL_CAPABILITIES": "true",
        "DBA_ALLOWED_ROOTS": str(source),
        "DBA_ALLOWED_LOCAL_ACTIONS": "scan",
    }))
    client, _ = _api_client(live_server)
    try:
        with sync_playwright() as playwright:
            browser = _edge(playwright)
            try:
                touch = module == "scripts"
                page = browser.new_page(viewport={"width": 1120, "height": 844}, has_touch=touch)
                page.set_default_timeout(10_000)
                _login(page, live_server)
                if touch:
                    page.get_by_role("button", name="切换到深色模式").click()
                    expect(page.locator("html")).to_have_attribute("data-theme", "dark")
                page.get_by_role("navigation", name="主导航").get_by_role("link", name=nav).click()
                page.get_by_role("button", name="目录批量导入").click()
                dialog = page.get_by_role("dialog", name=f"批量导入{kind}", exact=True)
                expect(dialog.locator("details")).to_have_count(0)
                expect(dialog.get_by_text("支持格式与识别规则", exact=True)).to_be_visible()
                scan_button = dialog.locator("footer").get_by_role("button", name="扫描", exact=True)
                expect(scan_button).to_be_visible()
                dialog.get_by_role("textbox", name="扫描目录").fill(str(source))
                dialog.get_by_role("button", name="扫描").click()
                expect(dialog.locator("details")).not_to_have_attribute("open", "")
                for width, theme in [(1120, "light"), (390, "dark")]:
                    page.set_viewport_size({"width": width, "height": 844})
                    page.evaluate("theme => document.documentElement.dataset.theme = theme", theme)
                    action = dialog.locator("footer").get_by_role("button", name="导入所选（2）", exact=True)
                    box, bounds = action.bounding_box(), dialog.bounding_box()
                    assert abs(box["x"] + box["width"] / 2 - bounds["x"] - bounds["width"] / 2) < 2
                    page.screenshot(path=str(tmp_path / f"scan-preview-{width}-{theme}.png"))
                page.set_viewport_size({"width": 1120, "height": 844})
                selected = dialog.get_by_role("checkbox", name=f"导入：{included.name}", exact=True)
                expect(selected).to_be_checked()
                expect(dialog.get_by_role("status", name="扫描结果")).to_contain_text(f"2 个{kind}可导入")
                expect(dialog.get_by_role("checkbox", name=re.compile("^导入："))).to_have_count(2)
                expect(dialog.get_by_role("checkbox", name=f"导入：{unrelated.name}", exact=True)).to_have_count(0)
                directory = dialog.get_by_role("textbox", name="扫描目录")
                choose = dialog.get_by_role("button", name="选择目录")
                rescan = dialog.get_by_role("button", name="重新扫描")
                assert abs(directory.bounding_box()["y"] - choose.bounding_box()["y"]) < 2
                assert abs(choose.bounding_box()["y"] - rescan.bounding_box()["y"]) < 2
                page.set_viewport_size({"width": 390, "height": 844})
                assert directory.bounding_box()["y"] < choose.bounding_box()["y"]
                assert abs(choose.bounding_box()["y"] - rescan.bounding_box()["y"]) < 2
                expect(dialog).to_have_css("padding-left", "0px")
                assert dialog.evaluate("(node) => node.scrollWidth <= node.clientWidth + 1")
                if touch:
                    assert choose.evaluate("(button) => button.offsetHeight") >= 44
                    assert dialog.get_by_role("button", name="关闭批量导入").evaluate("(button) => button.offsetWidth") >= 44
                assert client.get(f"/api/{module}/").json()["total"] == 0
                dialog.get_by_role("checkbox", name=f"导入：{excluded.name}", exact=True).uncheck()
                with page.expect_response(lambda response: "/api/scan/commit" in response.url) as committed:
                    dialog.get_by_role("button", name="导入所选（1）", exact=True).click()
                assert committed.value.status == 200
                expect(dialog.get_by_role("status", name="扫描结果")).to_contain_text("已导入 1 条，跳过重复 0 条。")
                expect(dialog.get_by_role("status", name="扫描结果")).to_contain_text(f"已入库 1 个{kind}")
                expect(dialog.locator("footer").get_by_role("button", name="重新扫描")).to_be_visible()
                page.screenshot(path=str(tmp_path / "scan-import-success.png"))
                dialog.locator("footer").get_by_role("button", name="确定", exact=True).click()
                expect(dialog).not_to_be_visible()
                expect(page.locator(".library-record-list")).to_contain_text(included.stem)
                assert page.evaluate("document.documentElement.scrollWidth <= document.documentElement.clientWidth + 1")
                stored = client.get(f"/api/{module}/").json()
                assert stored["total"] == 1
                assert stored["items"][0]["path" if module == "resources" else "file_path"] == str(included.resolve())
                for other in {"scripts", "articles", "resources"} - {module}:
                    assert client.get(f"/api/{other}/").json()["total"] == 0
                for path in (included, excluded, unrelated):
                    assert path.read_text(encoding="utf-8") == "test-only-index-content"
            finally:
                browser.close()
    finally:
        client.close()
