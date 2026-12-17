import { createContext, useContext, useEffect } from "react";
import { useQuery } from "@tanstack/react-query";
import { authApi, Session, setCsrfToken } from "../api/client";

type AuthContextValue = {
  session: Session | null;
  loading: boolean;
  refreshError: boolean;
};

const AuthContext = createContext<AuthContextValue | null>(null);
const SESSION_KEY = ["auth", "session"];

export function AuthProvider({ children }: { children: React.ReactNode }) {
  const status = useQuery({
    queryKey: SESSION_KEY,
    queryFn: ({ signal }) => authApi.status(signal),
    staleTime: 0,
    refetchOnWindowFocus: "always",
    refetchInterval: (query) => query.state.data?.authenticated ? 60_000 : false,
  });
  const session = status.data ?? null;
  useEffect(() => setCsrfToken(session?.csrf_token), [session]);
  const loading = status.isPending;
  const value = { session, loading, refreshError: status.isError };
  return <AuthContext.Provider value={value}>{children}</AuthContext.Provider>;
}

export function useAuth() {
  const context = useContext(AuthContext);
  if (!context) throw new Error("useAuth must be used inside AuthProvider");
  return context;
}
