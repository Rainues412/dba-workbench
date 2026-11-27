"""Keep the existing database cards within a four-row scroll viewport."""
import pytest
from playwright.sync_api import expect, sync_playwright

from test_browser_smoke import _api_client, _edge, _login


@pytest.mark.browser
def test_distribution_scrolls_after_four_rows(live_server, tmp_path):
    client, csrf = _api_client(live_server)
    names = ["Oracle", "MySQL", "PostgreSQL", "SQL Server", "Linux", "Redis", "MongoDB", "Windows", "其他"]
    for name in names:
        client.post("/api/articles/", json={"title": name + "资料", "wb_db": name}, headers={"X-CSRF-Token": csrf}).raise_for_status()
    with sync_playwright() as playwright:
        browser = _edge(playwright)
        try:
            page = browser.new_page(viewport={"width": 1440, "height": 1000})
            _login(page, live_server)
            grid = page.get_by_role("region", name="数据库类型分布", exact=True)
            expect(grid.locator(".database-distribution-item")).to_have_count(9)
            for width, theme in [(1440, "light"), (1440, "dark"), (980, "light"), (980, "dark"), (390, "light"), (390, "dark")]:
                page.set_viewport_size({"width": width, "height": 1000})
                page.evaluate("theme => document.documentElement.dataset.theme = theme", theme)
                grid.evaluate("el => el.scrollTop = 0")
                grid.scroll_into_view_if_needed()
                footer = page.locator(".database-distribution-footer")
                expect(footer).to_contain_text("显示 1–4 / 9 类" if width == 390 else "显示 1–8 / 9 类")
                expect(footer).to_contain_text("向下滚动查看其余类型")
                geometry = grid.evaluate("""el => {
                    const rect = el.getBoundingClientRect();
                    const items = [...el.children].map(item => item.getBoundingClientRect());
                    return { bottom: rect.bottom, height: rect.height,
                        scroll: el.scrollHeight, client: el.clientHeight,
                        columns: getComputedStyle(el).gridTemplateColumns.split(' ').length,
                        eighthBottom: items[7].bottom, ninthTop: items[8].top };
                }""")
                assert geometry["scroll"] > geometry["client"]
                assert abs(geometry["height"] - (4 * 84 + 3 * 10.4)) < 2
                assert geometry["columns"] == (1 if width == 390 else 2)
                if width != 390:
                    assert geometry["eighthBottom"] <= geometry["bottom"] + 1
                    assert geometry["ninthTop"] >= geometry["bottom"]
                before = page.evaluate("scrollY")
                grid.focus()
                page.keyboard.press("End")
                expect(grid).not_to_have_js_property("scrollTop", 0)
                assert page.evaluate("scrollY") == before
                grid.evaluate("el => el.scrollTop = el.scrollHeight")
                assert grid.evaluate("el => el.lastElementChild.getBoundingClientRect().bottom <= el.getBoundingClientRect().bottom + 1")
                expect(footer).to_contain_text("显示 6–9 / 9 类" if width == 390 else "显示 3–9 / 9 类")
                expect(footer).to_contain_text("已显示全部类型")
                assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
                page.locator(".database-panel").screenshot(path=str(tmp_path / f"distribution-scrolled-{width}-{theme}.png"))
                grid.evaluate("el => el.scrollTop = 0")
                page.locator(".database-panel").screenshot(path=str(tmp_path / f"distribution-four-rows-{width}-{theme}.png"))
            for count in [3, 0]:
                page.route("**/api/dashboard/database-distribution", lambda route: route.fulfill(json=[{"name": name, "count": 1} for name in names[:count]]))
                page.reload(wait_until="networkidle")
                expect(page.locator(".database-distribution-footer")).to_contain_text(f"显示 {1 if count else 0}–{count} / {count} 类")
                expect(page.locator(".database-distribution-footer")).to_contain_text("已显示全部类型")
        finally:
            browser.close()
            client.close()
