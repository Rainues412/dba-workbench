import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CrudPage, type CrudConfig } from "../components/CrudPage";
import { articlesConfig, tasksConfig } from "../pages/entityConfigs";

afterEach(() => { cleanup(); vi.useRealTimers(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

function show(config: CrudConfig) {
  vi.spyOn(window, "scrollBy").mockImplementation(() => undefined);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
  render(<MemoryRouter><QueryClientProvider client={client}><CrudPage config={config} /></QueryClientProvider></MemoryRouter>);
  return client;
}
function listResponse(path: string, row: Record<string, unknown>, total = 1) {
  const page = Number(new URL(path, "http://localhost").searchParams.get("page"));
  return Response.json({ items: [row], total, page, page_size: 10, pages: Math.ceil(total / 10), has_next: page < Math.ceil(total / 10), has_previous: page > 1 });
}

describe("review report CRUD regressions", () => {
  it("shows the full task description and retries copying the original text", async () => {
    const description = "第一行\n" + "instance-".repeat(60);
    vi.stubGlobal("fetch", vi.fn(async (path: string) => listResponse(path, { id: 1, title: "巡检", description })));
    const writeText = vi.fn().mockRejectedValueOnce(new Error("denied")).mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    show(tasksConfig);
    const summary = await screen.findByText(/^第一行/);
    fireEvent.mouseEnter(summary);
    const copy = screen.getByRole("button", { name: "复制任务说明" });
    expect(copy.previousElementSibling?.textContent).toBe(description);
    fireEvent.click(copy);
    await screen.findByRole("alert");
    fireEvent.click(copy);
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
    expect(writeText).toHaveBeenLastCalledWith(description);
    fireEvent.mouseLeave(copy);
    expect(copy).not.toBeInTheDocument();
    act(() => summary.focus());
    screen.getByRole("button", { name: "复制任务说明" }).focus();
    fireEvent.keyDown(document, { key: "Escape" });
    expect(summary).toHaveFocus();
    expect(screen.queryByRole("button", { name: "复制任务说明" })).toBeNull();
  });

  it("opens an in-app deletion confirmation and cancels without writing", async () => {
    const nativeConfirm = vi.spyOn(window, "confirm");
    const fetch = vi.fn(async (path: string) => listResponse(path, { id: 1, revision: 4, title: "交大rds磁盘扩容" }));
    vi.stubGlobal("fetch", fetch);
    show(tasksConfig);
    const trigger = await screen.findByRole("button", { name: "删除" });
    trigger.focus(); fireEvent.click(trigger);
    const dialog = screen.getByRole("alertdialog");
    expect(within(dialog).getByText("交大rds磁盘扩容")).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "取消" })).toHaveFocus();
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(trigger).toHaveFocus();
    expect(fetch.mock.calls.every((args) => !((args as unknown[])[1] as RequestInit)?.method)).toBe(true);
    expect(nativeConfirm).not.toHaveBeenCalled();
  });

  it("prevents duplicate deletion and dismissal while pending and allows retry after failure", async () => {
    let finish: (response: Response) => void = () => {};
    const writes: RequestInit[] = [];
    vi.stubGlobal("fetch", vi.fn(async (path: string, init?: RequestInit) => {
      if (init?.method === "DELETE") {
        writes.push(init);
        return new Promise<Response>((resolve) => { finish = resolve; });
      }
      return listResponse(path, { id: 1, revision: 4, title: "待删除任务" });
    }));
    show(tasksConfig);
    fireEvent.click(await screen.findByRole("button", { name: "删除" }));
    fireEvent.click(screen.getByRole("button", { name: "确认删除" }));
    const pending = screen.getByRole("button", { name: "正在删除…" });
    expect(pending).toBeDisabled();
    fireEvent.click(pending);
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.getByRole("alertdialog")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "取消" })).toHaveAttribute("aria-disabled", "true");
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(screen.getByRole("alertdialog")).toBeInTheDocument();
    expect(writes).toHaveLength(1);
    expect(new Headers(writes[0].headers).get("If-Match")).toBe("4");
    await act(async () => finish(Response.json({ detail: "记录已变更，请刷新后重试" }, { status: 409 })));
    expect(await screen.findByRole("alert")).toHaveTextContent("记录已变更，请刷新后重试");
    expect(screen.getByRole("alertdialog")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "确认删除" }));
    await act(async () => finish(new Response(null, { status: 204 })));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(screen.getByText("已删除“待删除任务”").closest('[role="status"]')).toBeInTheDocument();
    expect(writes).toHaveLength(2);
  });

  it.each(["2026-11-27 18:30:45", "2026-11-27T18:30:45", "2026-11-27T18:30:45Z", "2026-11-28T02:30:45+08:00"])("shows task creation time %s in local time", async (created_at) => {
    vi.stubGlobal("fetch", vi.fn(async (path: string) => listResponse(path, { id: 1, revision: 1, title: "本地时间任务", created_at })));
    show(tasksConfig);
    const instant = new Date("2026-11-27T18:30:45Z");
    const parts = new Intl.DateTimeFormat("en-CA", { year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23" }).formatToParts(instant);
    const part = (type: string) => parts.find((item) => item.type === type)!.value;
    const expected = `${part("year")}-${part("month")}-${part("day")} ${part("hour")}:${part("minute")}:${part("second")}`;
    const row = await screen.findByRole("row", { name: /本地时间任务/ });
    expect(within(row).getByText(expected)).toBeInTheDocument();
  });

  it.each(["2026-11-27", "invalid date", ""])("handles legacy or absent task creation time %s", async (created_at) => {
    vi.stubGlobal("fetch", vi.fn(async (path: string) => listResponse(path, { id: 1, revision: 1, title: "旧任务时间", created_at })));
    show(tasksConfig);
    const row = await screen.findByRole("row", { name: /旧任务时间/ });
    expect(within(row).getAllByRole("cell")[4]).toHaveTextContent(created_at || "—");
  });

  it("keeps rows while paging and preserves them with a retry notice after a background failure", async () => {
    let resolveNext: ((response: Response) => void) | undefined;
    let failing = false;
    vi.stubGlobal("fetch", vi.fn((path: string) => {
      if (failing) return Promise.resolve(Response.json({}, { status: 500 }));
      if (new URL(path, "http://localhost").searchParams.get("page") === "2") return new Promise<Response>((resolve) => { resolveNext = resolve; });
      return Promise.resolve(listResponse(path, { id: 1, revision: 1, title: "第一页任务", priority: "高", status: "待处理" }, 20));
    }));
    const client = show(tasksConfig);
    await screen.findByText("第一页任务");
    fireEvent.click(screen.getByRole("button", { name: "第 2 页" }));
    expect(screen.getByText("第一页任务")).toBeInTheDocument();
    expect(screen.queryByRole("status", { name: "正在加载列表" })).not.toBeInTheDocument();
    expect(screen.getByText("正在更新 ·")).toBeInTheDocument();
    await waitFor(() => expect(resolveNext).toBeDefined());
    await act(async () => resolveNext!(listResponse("/api/tasks/?page=2", { id: 2, revision: 1, title: "第二页任务", priority: "中", status: "待处理" }, 20)));
    await screen.findByText("第二页任务");
    failing = true;
    await act(async () => { await client.invalidateQueries({ queryKey: ["tasks"] }); });
    expect(await screen.findByText("更新失败，当前显示上次加载的内容。")).toBeInTheDocument();
    expect(screen.getByText("第二页任务")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "第 2 页" })).toHaveAttribute("aria-current", "page");
  });

  it("waits for the request before confirming a task and keeps failures in that row", async () => {
    let finish = () => {};
    let row = { id: 6, revision: 1, title: "反馈测试", status: "待处理", priority: "中" };
    let writes = 0;
    vi.stubGlobal("fetch", vi.fn(async (path: string, init?: RequestInit) => {
      if (init?.method === "PUT") {
        if (++writes > 1) return Response.json({ detail: "更新失败，请重试" }, { status: 500 });
        return new Promise<Response>((resolve) => { finish = () => {
          row = { ...row, ...JSON.parse(String(init.body)), revision: row.revision + 1 };
          resolve(Response.json(row));
        }; });
      }
      return listResponse(path, row);
    }));
    show(tasksConfig);
    const complete = await screen.findByRole("button", { name: "完成" });
    const task = within(screen.getByRole("row", { name: /反馈测试/ }));
    vi.useFakeTimers();
    fireEvent.click(complete);
    fireEvent.click(screen.getByRole("button", { name: "完成" }));
    await act(async () => { await vi.advanceTimersByTimeAsync(700); });
    expect(writes).toBe(1);
    expect(complete).toHaveAttribute("data-phase", "pending");
    await act(async () => { finish(); await vi.advanceTimersByTimeAsync(499); });
    expect(complete).toHaveAttribute("data-phase", "success");
    expect(task.getByRole("status")).toHaveTextContent("任务已完成");
    await act(async () => { await vi.advanceTimersByTimeAsync(40); });
    fireEvent.click(task.getByRole("button", { name: "恢复" }));
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(task.getByRole("alert")).toHaveTextContent("更新失败，请重试");
    expect(task.getByRole("button", { name: "恢复" })).not.toHaveAttribute("aria-disabled");
  });

  it("holds a filtered row through a concurrent refresh and then focuses the search", async () => {
    let completed = false;
    const row = { id: 6, revision: 1, title: "筛选任务", status: "待处理", is_overdue: true };
    vi.stubGlobal("fetch", vi.fn(async (path: string, init?: RequestInit) => {
      if (init?.method === "PUT") { completed = true; return Response.json({ ...row, status: "已完成", revision: 2 }); }
      if (completed) return Response.json({ items: [], total: 0, page: 1, page_size: 10, pages: 1 });
      return listResponse(path, row);
    }));
    const client = show(tasksConfig);
    await screen.findByText("筛选任务");
    fireEvent.click(screen.getByRole("button", { name: "仅看逾期" }));
    const complete = screen.getByRole("button", { name: "完成" });
    await waitFor(() => expect(complete).toBeEnabled());
    vi.useFakeTimers();
    complete.focus();
    fireEvent.click(complete);
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(complete).toHaveAttribute("data-phase", "success");
    await act(async () => { await client.invalidateQueries({ queryKey: ["tasks"] }); await vi.advanceTimersByTimeAsync(10); });
    expect(complete).toBeInTheDocument();
    await act(async () => { await vi.advanceTimersByTimeAsync(550); });
    expect(screen.queryByText("筛选任务")).not.toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "按标题搜索任务" })).toHaveFocus();
  });
  it.each([500, 404])("does not show a create/save form after detail HTTP %s; retry updates the existing revision", async (status) => {
    let failing = true;
    const row = { id: 7, revision: 6, title: "已有任务", priority: "高", status: "待处理", due_date: "", description: "" };
    const writes: Array<{ path: string; init: RequestInit }> = [];
    vi.stubGlobal("fetch", vi.fn(async (path: string, init?: RequestInit) => {
      if (init?.method === "PUT" || init?.method === "POST") { writes.push({ path, init }); return Response.json(row); }
      if (path.startsWith("/api/tasks/?")) return listResponse(path, row);
      if (path === "/api/tasks/7") return failing ? Response.json({}, { status }) : Response.json(row);
      throw new Error(`Unexpected request: ${path}`);
    }));
    show(tasksConfig);
    fireEvent.click(await screen.findByRole("button", { name: "编辑" }));
    const dialog = await screen.findByRole("dialog");
    await within(dialog).findByText("详情加载失败，未进入新增模式，请重试");
    expect(within(dialog).getByRole("heading", { name: "编辑任务" })).toBeInTheDocument();
    expect(within(dialog).queryByRole("heading", { name: "新增任务" })).not.toBeInTheDocument();
    expect(within(dialog).queryByLabelText("任务")).not.toBeInTheDocument();
    expect(within(dialog).queryByRole("button", { name: "保存" })).not.toBeInTheDocument();
    expect(dialog.querySelector("form")).toBeNull();
    expect(writes).toHaveLength(0);
    failing = false;
    fireEvent.click(within(dialog).getByRole("button", { name: "重试" }));
    const title = await screen.findByLabelText("任务");
    expect(title).toHaveValue("已有任务");
    fireEvent.change(title, { target: { value: "修改后的任务" } });
    fireEvent.submit(title.closest("form")!);
    await waitFor(() => expect(writes).toHaveLength(1));
    expect(writes[0].path).toBe("/api/tasks/7");
    expect(writes[0].init.method).toBe("PUT");
    expect(new Headers(writes[0].init.headers).get("If-Match")).toBe("6");
    expect(JSON.parse(String(writes[0].init.body)).title).toBe("修改后的任务");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });

  it("sends combined task status/priority filters and resets pagination to page one", async () => {
    const requests: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (path: string) => {
      requests.push(path);
      return listResponse(path, { id: 2, revision: 1, title: "筛选任务", description: "需要优先处理", priority: "高", status: "进行中", due_date: "2020-01-01", is_overdue: 1 }, 30);
    }));
    show(tasksConfig);
    await screen.findByText("筛选任务");
    expect(screen.getByTitle("高优先级")).toHaveTextContent(/^高$/);
    expect(screen.getByText("已逾期", { selector: ".badge" })).toBeInTheDocument();
    expect(screen.getByText(/已逾期 \d+ 天/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "第 2 页" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "第 2 页" })).toHaveAttribute("aria-current", "page"));
    fireEvent.change(screen.getByLabelText("筛选任务状态"), { target: { value: "进行中" } });
    await waitFor(() => {
      const params = new URL(requests.at(-1)!, "http://localhost").searchParams;
      expect(params.get("status")).toBe("进行中");
      expect(params.get("page")).toBe("1");
    });
    fireEvent.change(screen.getByLabelText("筛选任务优先级"), { target: { value: "高" } });
    await waitFor(() => {
      const params = new URL(requests.at(-1)!, "http://localhost").searchParams;
      expect(params.get("status")).toBe("进行中");
      expect(params.get("priority")).toBe("高");
      expect(params.get("page")).toBe("1");
    });
    fireEvent.click(screen.getByRole("button", { name: "仅看逾期" }));
    await waitFor(() => {
      const params = new URL(requests.at(-1)!, "http://localhost").searchParams;
      expect(params.get("overdue")).toBe("1");
      expect(screen.getByRole("button", { name: "仅看逾期" })).toHaveAttribute("aria-pressed", "true");
    });
    fireEvent.change(screen.getByLabelText("筛选任务状态"), { target: { value: "" } });
    await waitFor(() => {
      const params = new URL(requests.at(-1)!, "http://localhost").searchParams;
      expect(params.has("status")).toBe(false);
      expect(params.get("priority")).toBe("高");
      expect(params.get("overdue")).toBe("1");
    });
  });

  it("toggles article favorite and pin using the latest row revision and supports favorite filtering", async () => {
    let row = { id: 5, revision: 3, title: "知识条目", is_favorite: 0, is_pinned: 0 };
    const writes: Array<{ path: string; init: RequestInit }> = [];
    const reads: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (path: string, init?: RequestInit) => {
      if (init?.method === "PUT") {
        writes.push({ path, init });
        row = { ...row, ...JSON.parse(String(init.body)), revision: row.revision + 1 };
        return Response.json(row);
      }
      reads.push(path);
      return listResponse(path, row);
    }));
    show({ ...articlesConfig, classification: undefined, fileLinks: undefined });
    fireEvent.click(await screen.findByRole("button", { name: /^收藏$/ }));
    await screen.findByRole("button", { name: "取消收藏" });
    expect(screen.queryByText("记录已更新")).not.toBeInTheDocument();
    expect(writes[0].path).toBe("/api/articles/5");
    expect(new Headers(writes[0].init.headers).get("If-Match")).toBe("3");
    expect(JSON.parse(String(writes[0].init.body))).toEqual({ is_favorite: 1 });
    fireEvent.click(screen.getByRole("button", { name: /^置顶$/ }));
    await screen.findByRole("button", { name: "取消置顶" });
    expect(new Headers(writes[1].init.headers).get("If-Match")).toBe("4");
    expect(JSON.parse(String(writes[1].init.body))).toEqual({ is_pinned: 1 });
    fireEvent.click(screen.getByRole("button", { name: "取消收藏" }));
    await screen.findByRole("button", { name: /^收藏$/ });
    expect(new Headers(writes[2].init.headers).get("If-Match")).toBe("5");
    expect(JSON.parse(String(writes[2].init.body))).toEqual({ is_favorite: 0 });
    fireEvent.click(screen.getByRole("button", { name: "取消置顶" }));
    await screen.findByRole("button", { name: /^置顶$/ });
    expect(new Headers(writes[3].init.headers).get("If-Match")).toBe("6");
    expect(JSON.parse(String(writes[3].init.body))).toEqual({ is_pinned: 0 });
    fireEvent.click(screen.getByRole("checkbox", { name: "只看收藏" }));
    await waitFor(() => expect(new URL(reads.at(-1)!, "http://localhost").searchParams.get("favorite_only")).toBe("1"));
  });

  it("views and restores archived tasks, resets pagination and clears incompatible overdue filters", async () => {
    const requests: string[] = [];
    const writes: RequestInit[] = [];
    const row = { id: 4, revision: 9, title: "归档任务", status: "已完成", priority: "高", is_archived: 1, created_at: "2020-01-01" };
    vi.stubGlobal("fetch", vi.fn(async (path: string, init?: RequestInit) => {
      if (init?.method === "PUT") { writes.push(init); return Response.json({ ...row, status: "待处理", revision: 10 }); }
      requests.push(path);
      return listResponse(path, row, 30);
    }));
    show(tasksConfig);
    await screen.findByText("归档任务");
    expect(screen.getByRole("columnheader", { name: "创建时间" })).toBeInTheDocument();
    expect(within(screen.getByLabelText("筛选任务状态")).getAllByRole("option").map((option) => option.textContent)).toEqual(["全部状态", "待处理", "进行中", "已完成"]);
    expect(screen.queryByRole("button", { name: "旧任务归档" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "第 2 页" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "第 2 页" })).toHaveAttribute("aria-current", "page"));
    fireEvent.click(screen.getByRole("button", { name: "仅看逾期" }));
    await waitFor(() => expect(new URL(requests.at(-1)!, "http://localhost").searchParams.get("overdue")).toBe("1"));
    fireEvent.click(screen.getByRole("button", { name: "查看归档" }));
    await waitFor(() => {
      const params = new URL(requests.at(-1)!, "http://localhost").searchParams;
      expect(params.get("archived")).toBe("1");
      expect(params.get("page")).toBe("1");
      expect(params.has("status")).toBe(false);
      expect(params.has("overdue")).toBe(false);
    });
    expect(screen.getByRole("heading", { name: "归档任务" })).toBeInTheDocument();
    expect(screen.queryByLabelText("筛选任务状态")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "仅看逾期" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "新增" })).not.toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: "恢复" })).not.toBeDisabled());
    fireEvent.click(screen.getByRole("button", { name: "恢复" }));
    await waitFor(() => expect(writes).toHaveLength(1));
    expect(new Headers(writes[0].headers).get("If-Match")).toBe("9");
    expect(JSON.parse(String(writes[0].body))).toEqual({ status: "待处理" });
    fireEvent.click(screen.getByRole("button", { name: "返回任务列表" }));
    await waitFor(() => {
      const params = new URL(requests.at(-1)!, "http://localhost").searchParams;
      expect(params.has("overdue")).toBe(false);
      expect(params.has("archived")).toBe(false);
    });
    expect(screen.getByLabelText("筛选任务状态")).toHaveValue("");
  });

  it("keeps the archive return button available after load errors and empty results without touching browser archives", async () => {
    const key = "wb_dba_workbench_tasks_archive";
    const legacy = JSON.stringify([{ title: "保留旧浏览器数据" }]);
    localStorage.setItem(key, legacy);
    let fail = true;
    vi.stubGlobal("fetch", vi.fn(async (path: string) => {
      const archived = new URL(path, "http://localhost").searchParams.get("archived") === "1";
      if (archived && fail) return Response.json({}, { status: 500 });
      return archived ? Response.json({ items: [], total: 0, page: 1, page_size: 10, pages: 0 }) : listResponse(path, { id: 1, revision: 1, title: "普通任务", status: "待处理" });
    }));
    show(tasksConfig);
    await screen.findByText("普通任务");
    fireEvent.click(screen.getByRole("button", { name: "查看归档" }));
    expect(screen.queryByText("普通任务")).not.toBeInTheDocument();
    await screen.findByText("数据加载失败");
    expect(screen.getByRole("button", { name: "返回任务列表" })).toBeEnabled();
    fail = false;
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    await screen.findByText("没有已归档任务");
    fireEvent.click(screen.getByRole("button", { name: "返回任务列表" }));
    await screen.findByText("普通任务");
    expect(screen.getByLabelText("筛选任务状态")).toHaveValue("");
    expect(localStorage.getItem(key)).toBe(legacy);
    localStorage.removeItem(key);
  });
});
