import { describe, expect, it } from "vitest";
import { databaseMeta } from "../components/DatabaseLabel";

describe("database label palette", () => {
  it("keeps the official MongoDB green distinct from MySQL and Other", () => {
    expect(databaseMeta.MongoDB.color).toBe("#00684a");
    expect(databaseMeta.MongoDB.color).not.toBe(databaseMeta.MySQL.color);
    expect(databaseMeta.MongoDB.tint).not.toBe(databaseMeta.MySQL.tint);
    expect(databaseMeta.MongoDB.color).not.toBe(databaseMeta["其他"].color);
  });
  it("gives Windows a distinct color and tint from every other category", () => {
    const windows = databaseMeta.Windows;
    expect(windows.icon).toBeTruthy();
    for (const [name, meta] of Object.entries(databaseMeta)) {
      if (name === "Windows") continue;
      expect(windows.color).not.toBe(meta.color);
      expect(windows.tint).not.toBe(meta.tint);
    }
  });
});

it("keeps Redis distinct from Oracle", () => {
  expect(databaseMeta.Redis.color).not.toBe(databaseMeta.Oracle.color);
  expect(databaseMeta.Redis.tint).not.toBe(databaseMeta.Oracle.tint);
});
