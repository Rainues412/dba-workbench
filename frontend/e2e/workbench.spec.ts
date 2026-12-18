import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Locator, type Page } from "@playwright/test";

// The Rust test owns a new database and only passes this short-lived session to its child.
const launch = new URL(process.env.WORKBENCH_E2E_URL!);
const button = (scope: Page | Locator, name: string) => scope.getByRole("button", { name, exact: true });
const nav = (page: Page, name: string) =>
  page.getByRole("navigation", { name: "主导航" }).getByRole("link", { name, exact: true });

test.beforeEach(async ({ page }) => {
  await page.goto(launch.href);
  await expect(nav(page, "工作台")).toBeVisible();
  expect(await page.evaluate(() => !location.hash)).toBe(true);
});

async function create(page: Page, module: string, body: Record<string, string>) {
  const status = await page.evaluate(
    async ({ module, body }) => {
      const headers = new Headers({ "X-DBA-Desktop-Token": sessionStorage.getItem("dba-desktop-token")! });
      const session = await (await fetch("/api/auth/status", { headers })).json();
      headers.set("X-CSRF-Token", session.csrf_token);
      headers.set("Content-Type", "application/json");
      return (await fetch("/api/" + module + "/", { method: "POST", headers, body: JSON.stringify(body) })).status;
    },
    { module, body },
  );
  expect(status).toBe(200);
}

test("keyboard navigation, narrow layout and collapsed sidebar", async ({ page }) => {
  await button(page, "收起侧栏").click();
  await button(page, "展开侧栏").click();
  await page.setViewportSize({ width: 720, height: 900 });
  for (const label of ["脚本库", "知识库", "任务管理", "客户项目", "资源中心"]) {
    const link = nav(page, label);
    await link.press("Enter");
    await expect(link).toHaveAttribute("aria-current", "page");
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  }
});

test("tasks preserve full text, keyboard date selection, edits, cancellation and deletion", async ({ page }) => {
  const title = "<img src=x onerror=alert(1)>";
  const description = "说明\n" + "instance-".repeat(400);
  await create(page, "tasks", { title, description, due_date: "2026-11-19" });
  await nav(page, "任务管理").click();
  const row = page.locator(".task-row").filter({ hasText: title });
  await expect(row.locator("img")).toHaveCount(0);
  await row.locator(".task-description small").hover();
  const text = page.locator(".task-description-text");
  await text.hover();
  expect(await text.textContent()).toBe(description);
  expect(await text.evaluate((e) => e.scrollHeight > e.clientHeight && e.scrollWidth <= e.clientWidth)).toBe(true);
  await page.keyboard.press("Escape");
  await expect(text).toBeHidden();
  await button(row, "编辑").click();
  const dialog = page.getByRole("dialog", { name: "编辑任务" });
  const deadline = dialog.getByLabel("截止日期", { exact: true });
  await deadline.click();
  const calendar = page.getByRole("dialog", { name: "选择日期" });
  await expect(calendar).toBeVisible();
  await deadline.press("ArrowDown");
  await expect(calendar.getByRole("gridcell", { name: /2026年11月19日/ })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(deadline).toBeFocused();
  await button(dialog, "清除日期").click();
  await button(dialog, "保存").click();
  await expect(row).toContainText("未设置");
  await button(row, "删除").click();
  const confirm = page.getByRole("alertdialog");
  await button(confirm, "取消").click();
  await expect(button(row, "删除")).toBeFocused();
  await button(row, "删除").click();
  await button(confirm, "确认删除").click();
  await expect(row).toHaveCount(0);
});

test("customers sort by status and keep multiple chat platforms", async ({ page }) => {
  await create(page, "customers", { name: "Alpha", status: "已结束" });
  await nav(page, "客户项目").click();
  await button(page, "新增客户").click();
  const editor = page.getByRole("dialog");
  await editor.getByLabel("客户名", { exact: true }).fill("Zulu");
  await editor.getByLabel("状态", { exact: true }).selectOption("活跃");
  await editor.getByLabel("客户群聊名").fill("一群");
  await editor.getByRole("combobox", { name: "客户群聊平台" }).fill("自定义");
  await button(editor, "选择客户群聊平台").click();
  await editor.getByRole("option", { name: "钉钉" }).click();
  await button(editor, "添加群聊").click();
  await editor.getByLabel("客户群聊名").last().fill("二群");
  await editor.getByRole("combobox", { name: "客户群聊平台" }).last().fill("飞书");
  await button(editor, "保存").click();
  await expect(editor).toBeHidden();
  await page.reload();
  await expect(page.locator(".customer-identity strong")).toHaveText(["Zulu", "Alpha"]);
  await expect(page.locator(".customer-chat-name")).toHaveText(["一群", "二群"]);
  await expect(page.locator(".customer-platform")).toHaveText(["钉钉", "飞书"]);
});

test("script preview keeps text literal and search highlights the title", async ({ page }) => {
  const title = "Oracle RAC 定位";
  await create(page, "scripts", { title, db_type: "Oracle", content: "select '<img src=x>';" });
  await nav(page, "脚本库").click();
  const open = button(page, "预览：" + title);
  await expect(open).toHaveAttribute("title", title);
  await open.click();
  const preview = page.locator(".library-preview");
  await expect(preview.locator(".script-code-line")).toContainText("<img src=x>");
  await expect(preview.locator(".script-code-line img")).toHaveCount(0);
  await nav(page, "工作台").click();
  await page.getByRole("combobox", { name: "跨模块搜索关键词" }).fill("RAC");
  const result = page.getByRole("option", { name: /Oracle RAC/ });
  await expect(result.locator("mark")).toHaveText("RAC");
  await result.click();
  await expect(nav(page, "脚本库")).toHaveAttribute("aria-current", "page");
});

test("browser vault uses the master password and locks on reload", async ({ page }) => {
  test.setTimeout(60000);
  await nav(page, "密码保险箱").click();
  const gate = page.getByRole("region", { name: "创建本地保险箱" });
  const master = "local-test-only";
  await gate.getByLabel("保险箱主密码").fill(master);
  await gate.getByLabel("确认主密码").fill(master);
  await gate.getByLabel("问题 1").fill("测试问题");
  await gate.getByLabel("答案 1").fill("测试答案");
  await button(gate, "创建并解锁").click();
  await expect(button(page, "立即锁定")).toBeVisible({ timeout: 20000 });
  await button(page, "新增条目").click();
  const editor = page.getByRole("dialog", { name: "新增保险箱条目" });
  await editor.getByLabel("名称或备注").fill("隔离条目");
  await editor.getByLabel("密码", { exact: true }).fill("local-item-only");
  await editor.getByRole("combobox", { name: "分类" }).fill("工作");
  await button(editor, "保存").click();
  const item = page.getByRole("heading", { name: "隔离条目" });
  await expect(item).toBeVisible();
  await page.reload();
  const unlock = page.getByRole("region", { name: "解锁保险箱" });
  await expect(unlock).toBeVisible();
  await expect(item).toHaveCount(0);
  await unlock.getByLabel("保险箱主密码").fill(master);
  await button(unlock, "解锁").click();
  await expect(item).toBeVisible({ timeout: 15000 });
  await button(page, "立即锁定").click();
  await expect(unlock).toBeVisible();

  await button(unlock, "忘记主密码").click();
  const recovery = page.getByRole("dialog", { name: "恢复保险箱主密码" });
  await recovery.getByLabel("测试问题").fill("测试答案");
  await button(recovery, "验证答案").click();
  const next = "new-test-only";
  await recovery.getByLabel("新主密码", { exact: true }).fill(next);
  await recovery.getByLabel("确认新主密码").fill(next);
  await button(recovery, "确认重置").click();
  await expect(recovery).toBeHidden({ timeout: 10000 });
  await unlock.getByLabel("保险箱主密码").fill(next);
  await button(unlock, "解锁").click();
  await expect(item).toBeVisible({ timeout: 15000 });
});

test("overdue filters, complete and restore respect undated tasks", async ({ page }) => {
  await create(page, "tasks", { title: "检查逾期", due_date: "2001-01-01" });
  await create(page, "tasks", { title: "没有截止日期" });
  await nav(page, "任务管理").click();
  const past = page.locator(".task-row").filter({ hasText: "检查逾期" });
  const blank = page.locator(".task-row").filter({ hasText: "没有截止日期" });
  await expect(blank).toBeVisible();
  await expect(blank).not.toHaveClass(/is-overdue/);
  await expect(past).toHaveClass(/is-overdue/);
  await button(page, "仅看逾期").click();
  await expect(blank).toHaveCount(0);
  await button(page, "仅看逾期").click();
  await button(past, "完成").click();
  await expect(button(past, "恢复")).toBeVisible();
  await expect(past).not.toHaveClass(/is-overdue/);
  await button(past, "恢复").click();
  await expect(past).toHaveClass(/is-overdue/);
  await button(page, "查看归档").click();
  await expect(button(page, "新增")).toHaveCount(0);
  await button(page, "返回任务列表").click();
  await expect(blank).toBeVisible();
});

test("Markdown preview switches records, renders tables and preserves favorite filters", async ({ page }) => {
  for (const title of ["维护说明", "操作步骤"]) {
    const file = join(process.env.WORKBENCH_E2E_DOCUMENTS!, title + ".md");
    writeFileSync(file, "# " + title + "正文\n\n|字段|数值|\n|---|---|\n|A|1|");
    await create(page, "articles", { title, wb_db: "MySQL", file_path: file });
  }
  await nav(page, "知识库").click();
  for (const title of ["维护说明", "操作步骤"]) {
    await button(page, "预览：" + title).click();
    const markdown = page.locator(".library-markdown");
    await expect(markdown.getByRole("heading", { name: title + "正文" })).toBeVisible();
    await expect(markdown.getByRole("cell", { name: "A" })).toBeVisible();
  }
  const card = page.locator(".library-record").filter({ hasText: "操作步骤" });
  await button(card, "收藏").click();
  await expect(button(card, "取消收藏")).toBeVisible();
  const favorites = page.getByRole("checkbox", { name: "只看收藏" });
  await favorites.press("Space");
  await expect(button(page, "预览：维护说明")).toHaveCount(0);
  await expect(button(card, "取消收藏")).toBeVisible();
  await favorites.press("Space");
  await expect(button(page, "预览：维护说明")).toBeVisible();
});

test("linked documents render inside the workbench without executing file scripts", async ({ page }) => {
  test.skip(!process.env.DBA_FILE_VIEWER_HOME, "requires the portable preview resources");
  const root = process.env.WORKBENCH_E2E_DOCUMENTS!;
  const html = join(root, "报告 #1.html");
  const sql = join(root, "审计.sql");
  const pdf = join(root, "双页.pdf");
  const document = await page.context().newPage();
  await document.setContent("<p>First page</p><p style='break-before:page'>Second page</p>");
  await document.pdf({ path: pdf });
  await document.close();
  writeFileSync(html, "<h1>巡检结果</h1><script>document.body.textContent='unexpected'</script>");
  writeFileSync(sql, "SELECT '<img src=x>' AS 结果;");
  for (const [title, file] of [["独立报告", html], ["审计查询", sql], ["双页报告", pdf]]) {
    await create(page, "articles", { title, wb_db: "MySQL", file_path: file });
  }
  await nav(page, "知识库").click();
  await button(page, "预览：独立报告").click();
  const frame = page.frameLocator(".library-visual-frame");
  await expect(frame.frameLocator("#htmlPreviewFrame").getByRole("heading")).toHaveText("巡检结果");
  await frame.getByText("报告 #1.html", { exact: true }).click();
  await expect(frame.locator("#htmlSource")).toContainText("<script>");
  await button(page, "预览：审计查询").click();
  await expect(frame.locator("pre code")).toHaveText("SELECT '<img src=x>' AS 结果;");
  await expect(frame.locator("img")).toHaveCount(0);
  await button(page, "预览：双页报告").click();
  const reader = frame.frameLocator('iframe[title="PDF"]');
  await expect(reader.locator(".page canvas").first()).toBeVisible();
  await expect(reader.locator(".page")).toHaveCount(2);
  // PDF.js hides the arrow buttons when the workbench pane is narrow.
  await reader.locator("#pageNumber").fill("2");
  await reader.locator("#pageNumber").press("Enter");
  await expect(reader.locator("#pageNumber")).toHaveValue("2");
  await expect(reader.locator(".page").nth(1)).toBeInViewport();
  await reader.locator("#viewFindButton").click();
  await reader.locator("#findInput").fill("Second");
  await expect(reader.locator(".textLayer .highlight").first()).toHaveText("Second");
});

test("pagination, detail retry and optimistic updates keep the record identity", async ({ page }) => {
  for (let i = 0; i < 21; i++)
    await create(page, "resources", { name: "资源-" + String(i).padStart(2, "0"), kind: "安装包", wb_db: "Oracle" });
  await nav(page, "资源中心").click();
  await button(page, "第 2 页").click();
  await expect(button(page, "第 2 页")).toHaveAttribute("aria-current", "page");
  const pattern = /\/api\/resources\/\d+$/;
  await page.route(pattern, (route) => route.fulfill({ status: 503, json: { error: { message: "请重试" } } }));
  await page
    .getByRole("button", { name: /查看\/编辑/ })
    .first()
    .click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByText("详情加载失败，未进入新增模式，请重试")).toBeVisible();
  await expect(button(dialog, "保存")).toHaveCount(0);
  await page.unroute(pattern);
  await button(dialog, "重试").click();
  await expect(button(dialog, "保存")).toBeVisible();
  await dialog.getByLabel("名称", { exact: true }).fill("修改资源名称");
  const update = page.waitForRequest((r) => r.method() === "PUT" && r.url().includes("/api/resources/"));
  await button(dialog, "保存").click();
  expect((await update).headers()["if-match"]).toBeTruthy();
  await expect(dialog).toBeHidden();
});

test("browser requests reject missing session and invalid CSRF without a write", async ({ page }) => {
  const checks = await page.evaluate(async () => {
    const missing = await fetch("/api/auth/status");
    const denied = await fetch("/api/tasks/", {
      method: "POST",
      headers: {
        "X-DBA-Desktop-Token": sessionStorage.getItem("dba-desktop-token")!,
        "X-CSRF-Token": "invalid",
        "Content-Type": "application/json",
      },
      body: JSON.stringify({ title: "denied" }),
    });
    return [missing.status, denied.status];
  });
  expect(checks).toEqual([401, 403]);
  await nav(page, "任务管理").click();
  await expect(page.getByText("denied", { exact: true })).toHaveCount(0);
});

test("reading view keeps the document open across resizing and outline navigation", async ({ page }) => {
  const title = "目录定位";
  const file = join(process.env.WORKBENCH_E2E_DOCUMENTS!, title + ".md");
  const source = "# 日常维护\n\n" + "检查状态\n\n".repeat(45) + "## 验证结果\n\n正常";
  writeFileSync(file, source);
  await create(page, "articles", { title, wb_db: "MySQL", file_path: file });
  await nav(page, "知识库").click();
  await button(page, "预览：" + title).click();
  await expect(page.locator(".library-markdown h2")).toHaveText("验证结果");
  const handle = page.getByRole("separator", { name: "调整文件列表和预览宽度" });
  const width = (selector: string) => page.locator(selector).evaluate((e) => e.clientWidth);
  const categoryWidth = await width(".library-categories");
  const previewWidth = await width(".library-preview");
  const bounds = (await handle.boundingBox())!;
  const x = bounds.x + bounds.width / 2;
  const y = bounds.y + bounds.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x - 85, y, { steps: 10 });
  await page.mouse.up();
  await expect.poll(() => width(".library-preview")).toBeGreaterThan(previewWidth + 50);
  expect(await width(".library-categories")).toBe(categoryWidth);
  await button(page, "大屏阅读").click();
  await expect(page.locator(".library-reader:fullscreen")).toBeVisible();
  const toc = page.getByRole("navigation", { name: "文章目录" });
  await toc.getByRole("link", { name: /验证结果/ }).click();
  await expect(page.locator(".library-markdown h2")).toBeInViewport();
  await button(toc, "收起文章目录").click();
  await expect(toc).toBeHidden();
  await button(page, "展开目录").click();
  await expect(toc).toBeVisible();
  await button(page, "退出大屏阅读").click();
  await expect(page.locator(":fullscreen")).toHaveCount(0);
  expect(readFileSync(file, "utf8")).toBe(source);
});

test("scan indexes once and preview reads the latest script from disk", async ({ page }) => {
  const folder = join(process.env.WORKBENCH_E2E_DOCUMENTS!, "MySQL");
  mkdirSync(folder);
  const file = join(folder, "索引验证.sql");
  writeFileSync(file, "SELECT 100;");
  const counts = await page.evaluate(async (path) => {
    const headers = new Headers({ "X-DBA-Desktop-Token": sessionStorage.getItem("dba-desktop-token")! });
    const session = await (await fetch("/api/auth/status", { headers })).json();
    headers.set("X-CSRF-Token", session.csrf_token);
    headers.set("Content-Type", "application/json");
    async function post(action: string, body: unknown) {
      const res = await fetch("/api/scan/" + action, { method: "POST", headers, body: JSON.stringify(body) });
      if (!res.ok) throw new Error(action + " failed " + res.status);
      return res.json();
    }
    const { items } = await post("run", { paths: [path] });
    const first = await post("commit", { items });
    const second = await post("commit", { items });
    return [first.imported.script, second.imported.skipped];
  }, folder);
  expect(counts).toEqual([1, 1]);
  expect(readFileSync(file, "utf8")).toBe("SELECT 100;");
  writeFileSync(file, "SELECT 200;");
  await nav(page, "脚本库").click();
  await button(page, "预览：索引验证").click();
  await expect(page.locator(".library-preview")).toContainText("SELECT 200;");
});
