import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Shell } from "../components/Shell";

vi.mock("../auth/AuthContext", () => ({
  useAuth: () => ({ session: { user: { username: "owner" } }, logout: vi.fn() }),
}));
afterEach(() => {
  cleanup();
  localStorage.removeItem("dba-preference:sidebarCollapsed");
});

describe("sidebar navigation", () => {
  it("groups single-line links and labels collapsed controls", () => {
    render(<MemoryRouter><Routes><Route element={<Shell />}><Route index element={<div>首页</div>} /></Route></Routes></MemoryRouter>);

    const navigation = screen.getByRole("navigation", { name: "主导航" });
    for (const [name, labels] of [
      ["工作区", ["工作台", "任务管理", "客户项目"]],
      ["资料", ["知识库", "脚本库", "资源中心"]],
      ["安全", ["密码保险箱"]],
    ] as const) {
      const group = within(navigation).getByRole("group", { name });
      expect(within(group).getAllByRole("link").map((link) => link.textContent)).toEqual(labels);
    }

    const toggle = screen.getByRole("button", { name: "收起侧栏" });
    expect(toggle).toHaveAttribute("title", "收起侧栏");
    fireEvent.click(toggle);

    const expand = screen.getByRole("button", { name: "展开侧栏" });
    expect(expand).not.toHaveAttribute("title");
    expect(expand).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByRole("link", { name: "返回工作台" })).toHaveAttribute("title", "返回工作台");
  });

  it("shows a single full label only for collapsed navigation", () => {
    render(<MemoryRouter><Shell /></MemoryRouter>);
    const articles = screen.getByRole("link", { name: "知识库" });
    const vault = screen.getByRole("link", { name: "密码保险箱" });
    fireEvent.pointerEnter(articles);
    expect(screen.queryByRole("tooltip")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "收起侧栏" }));
    expect(articles).not.toHaveAttribute("title");
    fireEvent.pointerEnter(articles);
    expect(screen.getByRole("tooltip")).toHaveTextContent("知识库");
    fireEvent.pointerLeave(articles);
    expect(screen.queryByRole("tooltip")).not.toBeInTheDocument();
    fireEvent.pointerEnter(vault);
    expect(screen.getByRole("tooltip")).toHaveTextContent("密码保险箱");
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("tooltip")).not.toBeInTheDocument();
  });

  it("gives the expand button the same floating hint as collapsed navigation", () => {
    render(<MemoryRouter><Shell /></MemoryRouter>);
    const navigation = screen.getByRole("navigation", { name: "主导航" });
    const toggle = screen.getByRole("button", { name: "收起侧栏" });
    fireEvent.click(toggle);
    fireEvent.pointerEnter(toggle);
    expect(screen.getByRole("tooltip")).toHaveTextContent("展开侧栏");
    expect(screen.getByRole("tooltip")).toHaveClass("nav-hint");
    fireEvent.scroll(navigation);
    expect(screen.getByRole("tooltip")).toHaveTextContent("展开侧栏");
    fireEvent.pointerLeave(toggle);
    expect(screen.queryByRole("tooltip")).not.toBeInTheDocument();

    const focusVisible = vi.spyOn(toggle, "matches").mockReturnValueOnce(true);
    fireEvent.focus(toggle);
    focusVisible.mockRestore();
    expect(screen.getByRole("tooltip")).toHaveTextContent("展开侧栏");
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.queryByRole("tooltip")).not.toBeInTheDocument();
  });

  it("moves one shared active indicator to the selected link", () => {
    render(<MemoryRouter><Routes><Route element={<Shell />}><Route path="*" element={<div>内容</div>} /></Route></Routes></MemoryRouter>);
    const navigation = screen.getByRole("navigation", { name: "主导航" });
    const articles = within(navigation).getByRole("link", { name: "知识库" });
    expect(within(navigation).getByRole("link", { name: "工作台", current: "page" })).toBeInTheDocument();
    fireEvent.click(articles);
    expect(articles).toHaveAttribute("aria-current", "page");
    expect(navigation.querySelectorAll(".nav-active-indicator")).toHaveLength(1);
    expect(articles.querySelector(".nav-active-indicator")).toHaveAttribute("aria-hidden", "true");
    fireEvent.click(within(navigation).getByRole("link", { name: "脚本库" }));
    expect(articles).not.toHaveAttribute("aria-current");
    expect(within(navigation).getByRole("link", { name: "脚本库" }).querySelector(".nav-active-indicator")).not.toBeNull();
  });
});
