export function getPriorityMeta(priority: string) {
  if (["P0", "高", "紧急"].includes(priority))
    return { tone: "high", label: priority === "P0" ? "P0 紧急" : "高优先级" };
  if (["P1", "中", "重要"].includes(priority))
    return { tone: "medium", label: priority === "P1" ? "P1 重要" : "中优先级" };
  if (["P2", "低", "一般"].includes(priority))
    return { tone: "low", label: priority === "P2" ? "P2 一般" : "低优先级" };
  return { tone: "neutral", label: priority || "未设置优先级" };
}
