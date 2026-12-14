"""Keep database labels unchanged in compact single-line scroll rows."""
import pytest
from playwright.sync_api import expect, sync_playwright

from test_browser_smoke import _api_client, _edge, _login


@pytest.mark.browser
def test_distribution_single_line_rows_scroll(live_server, tmp_path):
    client, csrf = _api_client(live_server)
    names = ["Oracle", "MySQL", "PostgreSQL", "SQL Server", "Linux", "Redis", "MongoDB", "Windows", "其他"]
    for name in names:
        client.post("/api/articles/", json={"title": name + "资料", "wb_db": name}, headers={"X-CSRF-Token": csrf}).raise_for_status()
    for index in range(14):
        client.post("/api/tasks/", json={"title": f"待办任务 {index}"}, headers={"X-CSRF-Token": csrf}).raise_for_status()
    with sync_playwright() as playwright:
        browser = _edge(playwright)
        try:
            page = browser.new_page(viewport={"width": 1440, "height": 1000})
            _login(page, live_server)
            grid = page.get_by_role("region", name="数据库类型分布", exact=True)
            expect(grid.locator(".database-distribution-item")).to_have_count(9)
            for width, height, theme in [(1366, 768, "light"), (1920, 1030, "light"), (2560, 1440, "light"), (1920, 1080, "light"), (1920, 1080, "dark"), (1440, 800, "light"), (1440, 800, "dark"), (980, 900, "light"), (980, 900, "dark"), (390, 1000, "light"), (390, 1000, "dark")]:
                page.set_viewport_size({"width": width, "height": height})
                page.evaluate("theme => document.documentElement.dataset.theme = theme", theme)
                grid.evaluate("el => el.scrollTop = 0")
                grid.scroll_into_view_if_needed()
                footer = page.locator(".database-distribution-footer")
                first = grid.locator(".database-distribution-item").first
                expect(first).to_have_css("border-top-width", "0px")
                assert abs(first.evaluate("el => parseFloat(getComputedStyle(el).height)") - 41) < .01
                expect(first).to_have_css("border-bottom-width", "0px")
                assert abs(grid.evaluate("el => parseFloat(getComputedStyle(el).rowGap)") - 4) < .01
                label = first.locator(".database-label")
                expect(label).to_have_css("background-color", "rgba(0, 0, 0, 0)")
                page.get_by_role("heading", name="数据库类型分布", exact=True).hover()
                # Let the theme color transition settle before recording the resting fill.
                page.wait_for_timeout(200)
                background = first.evaluate("el => getComputedStyle(el).backgroundColor")
                assert background != "rgba(0, 0, 0, 0)"
                redis = grid.locator(".database-distribution-item").nth(5)
                assert redis.get_attribute("style") != first.get_attribute("style")
                label_style = label.get_attribute("style")
                first.hover()
                expect(first).not_to_have_css("background-color", background)
                assert label.get_attribute("style") == label_style
                page.locator(".database-panel").screenshot(path=str(tmp_path / f"distribution-hover-{width}-{theme}.png"))
                page.get_by_role("heading", name="数据库类型分布", exact=True).hover()
                expect(first).to_have_css("background-color", background)
                geometry = grid.evaluate("""el => ({ scroll: el.scrollHeight, client: el.clientHeight,
                    visible: [...el.children].filter(row => row.getBoundingClientRect().top < el.getBoundingClientRect().bottom - 1).length })""")
                expect(footer).to_contain_text(f"显示 1–{geometry['visible']} / 9 类")
                assert abs(first.locator('.progress-track').evaluate("el => parseFloat(getComputedStyle(el).height)") - 5) < .01
                assert label.evaluate("el => getComputedStyle(el).color") != first.evaluate("el => getComputedStyle(el).color")
                if theme == "light":
                    expect(label).to_have_css("color", "rgb(220, 38, 38)")
                assert grid.locator('.database-label').evaluate_all("els => new Set(els.map(el => getComputedStyle(el).color)).size") >= 8
                if width >= 941:
                    task_list = page.locator('.dashboard-task-list')
                    assert task_list.evaluate("el => el.scrollHeight > el.clientHeight")
                    assert task_list.locator('li').first.bounding_box()['height'] < 90
                    bounds = page.locator('.database-panel').bounding_box()
                    tasks = page.locator('.task-panel').bounding_box()
                    assert abs(bounds['height'] - tasks['height']) < 1
                    zoom = page.locator('.dashboard-page').evaluate("el => Number(getComputedStyle(el).zoom) || 1")
                    assert tasks['height'] / zoom < 550
                    spacing = page.locator('.dashboard-page').evaluate("""el => {
                        const hero = el.querySelector('.dashboard-hero').getBoundingClientRect();
                        const workspace = el.parentElement.getBoundingClientRect();
                        const page = el.getBoundingClientRect();
                        return {left: hero.left - workspace.left, right: workspace.right - hero.right,
                            top: (hero.top-page.top)/parseFloat(getComputedStyle(el).zoom || '1')};
                    }""")
                    gutter = {980: 29.4, 1366: 20, 1440: 24, 1920: 36, 2560: 48}[width]
                    assert abs(spacing['left'] - gutter) < 1
                    assert abs(spacing['right'] - gutter) < 1
                    assert abs(spacing['top'] - 25.6) < 1
                    if width >= 1920:
                        assert zoom > 1
                        heights = page.locator('.dashboard-grid').evaluate('''async el => {
                            const frames = [];
                            for (let i = 0; i < 6; i++) {
                                await new Promise(requestAnimationFrame);
                                frames.push(el.getBoundingClientRect().height);
                            }
                            return frames;
                        }''')
                        assert max(heights) - min(heights) < 1
                        hero = page.locator('.dashboard-hero').bounding_box()
                        assert abs(tasks['width'] - bounds['width']) < 1
                        assert abs(tasks['x'] - hero['x']) < 1
                        assert abs(bounds['x'] + bounds['width'] - hero['x'] - hero['width']) < 1
                        assert abs(hero['height'] / 136 - zoom) < .01
                        assert page.locator('.dashboard-page').bounding_box()['y'] + page.locator('.dashboard-page').bounding_box()['height'] <= height + 1
                assert geometry['scroll'] > geometry['client']
                expect(footer).to_contain_text("向下滚动查看其余类型")
                if width == 1920:
                    page.screenshot(path=str(tmp_path / f"workbench-fullscreen-{height}-{theme}.png"))
                assert grid.evaluate("""el => [...el.children].every(row => {
                    const label = row.querySelector('.database-label').getBoundingClientRect();
                    const bar = row.querySelector('.database-bar-row').getBoundingClientRect();
                    return bar.left >= label.right && Math.abs((label.top + label.bottom) / 2 - (bar.top + bar.bottom) / 2) < 1;
                })""")
                before = page.evaluate("scrollY")
                grid.focus()
                page.keyboard.press("End")
                if geometry["scroll"] > geometry["client"]:
                    expect(grid).not_to_have_js_property("scrollTop", 0)
                assert page.evaluate("scrollY") == before
                grid.evaluate("el => el.scrollTop = el.scrollHeight")
                assert grid.evaluate("el => el.lastElementChild.getBoundingClientRect().bottom <= el.getBoundingClientRect().bottom + 1")
                expect(footer).to_contain_text("–9 / 9 类")
                expect(footer).to_contain_text("已显示全部类型")
                assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
                page.locator(".database-panel").screenshot(path=str(tmp_path / f"distribution-scrolled-{width}-{theme}.png"))
                grid.evaluate("el => el.scrollTop = 0")
                page.locator(".database-panel").screenshot(path=str(tmp_path / f"distribution-single-line-{width}-{theme}.png"))
            for count in [3, 0]:
                page.route("**/api/dashboard/database-distribution", lambda route: route.fulfill(json=[{"name": name, "count": 1} for name in names[:count]]))
                page.reload(wait_until="networkidle")
                expect(page.locator(".database-distribution-footer")).to_contain_text(f"显示 {1 if count else 0}–{count} / {count} 类")
                expect(page.locator(".database-distribution-footer")).to_contain_text("已显示全部类型")
        finally:
            browser.close()
            client.close()
