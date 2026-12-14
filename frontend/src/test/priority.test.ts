import { expect, it } from "vitest";
import { getPriorityMeta } from "../taskPriority";

it.each([
  ["高", "high"],
  ["P0", "high"],
  ["紧急", "high"],
  ["P1", "medium"],
  ["中", "medium"],
  ["P2", "low"],
  ["一般", "low"],
  ["低", "low"],
  ["", "neutral"],
])("renders priority %s consistently", (value, tone) => {
  expect(getPriorityMeta(value).tone).toBe(tone);
});
