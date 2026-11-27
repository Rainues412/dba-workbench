import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, expect, it, vi } from "vitest";
import { AccountProfile } from "../components/AccountProfile";

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

it("uses the local profile name and never asks for an old login name", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => Response.json({ display_name: "", avatar: null, revision: 1, work_role: "", specialties: [], bio: "" })));
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
  render(<QueryClientProvider client={client}><AccountProfile userId={1} /></QueryClientProvider>);
  fireEvent.click(screen.getByRole("button", { name: "个人资料：本机用户" }));
  const input = await screen.findByRole("textbox", { name: "显示名称" });
  expect(input).toHaveAttribute("placeholder", "本机用户");
  expect(input).toHaveAttribute("title", "用于侧栏和仪表盘，留空时显示本机用户");
  expect(screen.queryByText(/登录名|用户名/)).not.toBeInTheDocument();
});
