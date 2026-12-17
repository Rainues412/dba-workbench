import { fireEvent, render, screen, cleanup, act } from "@testing-library/react";
import { QueryClient, QueryClientProvider, focusManager } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AuthProvider, useAuth } from "../auth/AuthContext";
import { listenForAppFocus } from "../api/focusRefresh";

let status: Record<string, unknown>;
let statusReads: number;
let failStatus: boolean;
let client: QueryClient;

function Probe() {
  const { session, loading, refreshError } = useAuth();
  return (
    <>
      <output>
        {loading ? "loading" : session?.authenticated ? session.user?.username || "active" : "signed out"}
      </output>
      <input aria-label="unsaved draft" />
      {refreshError && <p>refresh failed</p>}
    </>
  );
}

beforeEach(() => {
  statusReads = 0;
  failStatus = false;
  status = {
    authenticated: true,
    csrf_token: "first-csrf",
    user: { id: 1 },
  };
  client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
  focusManager.setEventListener(listenForAppFocus);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (path: string) => {
      if (path === "/api/auth/status") {
        statusReads++;
        if (failStatus) throw new TypeError("offline");
        return Response.json(status);
      }
      throw new Error(`Unexpected request ${path}`);
    }),
  );
});
afterEach(() => {
  cleanup();
  client.clear();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

async function mount() {
  render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <Probe />
      </AuthProvider>
    </QueryClientProvider>,
  );
  await screen.findByText("active");
}

describe("session refresh", () => {
  it("syncs on focus and visibility without clearing drafts, recovers after failure, and detects logout", async () => {
    await mount();
    fireEvent.change(screen.getByLabelText("unsaved draft"), { target: { value: "keep this" } });
    status = { ...status, user: { id: 1, username: "updated" } };
    act(() => window.dispatchEvent(new Event("focus")));
    await screen.findByText("updated");
    expect(screen.getByLabelText("unsaved draft")).toHaveValue("keep this");
    failStatus = true;
    act(() => window.dispatchEvent(new Event("focus")));
    await screen.findByText("refresh failed");
    expect(screen.getByLabelText("unsaved draft")).toHaveValue("keep this");
    failStatus = false;
    status = { authenticated: false };
    act(() => window.dispatchEvent(new Event("visibilitychange")));
    await screen.findByText("signed out");
    expect(screen.queryByText("refresh failed")).not.toBeInTheDocument();
  });

  it("refreshes authenticated sessions periodically while remaining mounted", async () => {
    vi.useFakeTimers();
    render(
      <QueryClientProvider client={client}>
        <AuthProvider>
          <Probe />
        </AuthProvider>
      </QueryClientProvider>,
    );
    await vi.waitFor(() => expect(screen.queryByText("active")).toBeInTheDocument());
    const previousReads = statusReads;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(statusReads).toBeGreaterThan(previousReads);
  });

});
