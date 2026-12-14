from contextlib import closing

import pytest
from playwright.sync_api import expect, sync_playwright

from test_browser_smoke import _api_client, _edge, _login


@pytest.mark.browser
def test_task_and_customer_workspace_gutters(live_server, tmp_path):
    client, csrf = _api_client(live_server)
    with closing(client), sync_playwright() as playwright:
        for path, record in [("tasks", {"title": "巡检任务"}), ("customers", {"name": "演示客户"})]:
            client.post(f"/api/{path}/", json=record, headers={"X-CSRF-Token": csrf}).raise_for_status()
        browser = _edge(playwright)
        try:
            page = browser.new_page(viewport={"width": 1920, "height": 1030}, reduced_motion="reduce")
            _login(page, live_server)
            nav = page.get_by_role("navigation", name="主导航")
            for module, title in [("任务管理", "巡检任务"), ("客户项目", "演示客户")]:
                nav.get_by_role("link", name=module, exact=True).click()
                expect(page.locator(".data-panel").get_by_text(title, exact=True).first).to_be_visible()
                for width, gutter in [(1366, 20), (1440, 24), (1920, 36), (2560, 48)]:
                    page.set_viewport_size({"width": width, "height": 1030})
                    workspace = page.locator(".workspace").bounding_box()
                    for selector in [".page-header", ".data-panel"]:
                        box = page.locator(selector).bounding_box()
                        assert abs(box["x"] - workspace["x"] - gutter) < 1
                        assert abs(box["width"] - workspace["width"] + 2 * gutter) < 1
                    for selector in [".data-panel .toolbar", ".data-panel .pagination"]:
                        assert page.locator(selector).evaluate("el => el.scrollWidth <= el.clientWidth")
                    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
                    if width == 1920:
                        page.screenshot(path=tmp_path / f"{module}.png")
        finally:
            browser.close()
