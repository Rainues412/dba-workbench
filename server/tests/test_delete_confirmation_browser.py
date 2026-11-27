"""Verify record deletion confirmation in the built UI with isolated data."""
import pytest
from playwright.sync_api import expect, sync_playwright

from test_browser_smoke import _api_client, _edge, _login


@pytest.mark.browser
def test_short_delete_confirmation_matches_native_dimensions(live_server, tmp_path):
    client, csrf = _api_client(live_server)
    client.post("/api/tasks/", headers={"X-CSRF-Token": csrf}, json={"title": "金程运维事件"}).raise_for_status()
    with sync_playwright() as playwright:
        browser = _edge(playwright)
        try:
            page = browser.new_page(viewport={"width": 1440, "height": 1000})
            _login(page, live_server)
            page.get_by_role("navigation", name="主导航").get_by_role("link", name="任务管理", exact=True).click()
            page.get_by_role("button", name="删除", exact=True).click()
            dialog = page.get_by_role("alertdialog")
            expect(dialog).to_have_css("transform", "none")
            expect(dialog.locator(".task-status-icon .lucide-clock-3")).to_be_visible()
            bounds = dialog.bounding_box()
            assert abs(bounds["width"] - 450) < 1 and abs(bounds["height"] - 152) < 1
            assert abs(bounds["y"] - 16) < 1
            dialog.screenshot(path=str(tmp_path / "delete-confirmation-short.png"))
        finally:
            browser.close()
            client.close()


@pytest.mark.browser
def test_delete_confirmation_layout_focus_pending_and_retry(live_server, tmp_path):
    client, csrf = _api_client(live_server)
    title = "交大rds磁盘扩容-" + "很长的任务名称用于检查弹窗换行" * 8
    client.post("/api/tasks/", headers={"X-CSRF-Token": csrf}, json={"title": title}).raise_for_status()
    with sync_playwright() as playwright:
        browser = _edge(playwright)
        try:
            page = browser.new_page(viewport={"width": 1440, "height": 1000})
            _login(page, live_server)
            page.get_by_role("navigation", name="主导航").get_by_role("link", name="任务管理", exact=True).click()
            trigger = page.get_by_role("button", name="删除", exact=True)
            trigger.click()
            dialog = page.get_by_role("alertdialog")
            cancel = dialog.get_by_role("button", name="取消", exact=True)
            confirm = dialog.get_by_role("button", name="确认删除", exact=True)
            expect(cancel).to_be_focused()
            cancel.press("Tab")
            expect(confirm).to_be_focused()
            confirm.press("Tab")
            expect(dialog.get_by_role("button", name="关闭删除确认")).to_be_focused()
            for width, theme in [(1440, "light"), (1440, "dark"), (390, "light"), (390, "dark")]:
                page.set_viewport_size({"width": width, "height": 1000})
                page.evaluate("theme => document.documentElement.dataset.theme = theme", theme)
                expect(dialog.get_by_text(title, exact=True)).to_be_visible()
                expect(dialog).to_have_css("transform", "none")
                assert dialog.evaluate("node => node.scrollWidth <= node.clientWidth")
                bounds = dialog.bounding_box()
                assert bounds["x"] >= 0 and bounds["x"] + bounds["width"] <= width
                assert bounds["width"] <= 450 and abs(bounds["y"] - 16) < 1
                expect(dialog.get_by_role("heading", name="确认删除？", exact=True)).to_be_visible()
                assert page.locator(".app-dialog-shade").evaluate("node => getComputedStyle(node).backdropFilter") == "none"
                expect(dialog.get_by_text("删除后无法撤销，请确认不再需要这条记录。", exact=True)).to_have_count(0)
                page.screenshot(path=str(tmp_path / f"delete-confirmation-{width}-{theme}.png"))
            page.keyboard.press("Escape")
            expect(dialog).to_have_count(0)
            expect(trigger).to_be_focused()
            trigger.click()
            pending = []
            page.route("**/api/tasks/*", lambda route: pending.append(route) if route.request.method == "DELETE" else route.continue_())
            confirm.click()
            expect(dialog.get_by_role("button", name="正在删除…")).to_be_disabled()
            page.keyboard.press("Escape")
            expect(dialog).to_be_visible()
            expect(cancel).to_have_attribute("aria-disabled", "true")
            expect(cancel).to_be_focused()
            cancel.press("Tab")
            expect(cancel).to_be_focused()
            cancel.press("Enter")
            expect(dialog).to_be_visible()
            assert len(pending) == 1
            pending.pop().fulfill(status=503, content_type="application/json", body='{"detail":"删除失败，请重试"}')
            expect(dialog.get_by_role("alert")).to_have_text("删除失败，请重试")
            confirm.click()
            expect(dialog.get_by_role("button", name="正在删除…")).to_be_disabled()
            assert len(pending) == 1
            pending.pop().continue_()
            expect(dialog).to_have_count(0)
            expect(page.locator(".task-title-cell")).to_have_count(0)
        finally:
            browser.close()
            client.close()
