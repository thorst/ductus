import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { presence } from "./client";

beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

test("a page nobody touches says idle after a minute, until someone does", () => {
  window.dispatchEvent(new Event("keydown"));
  expect(presence()).toBe("1");
  vi.advanceTimersByTime(59_000);
  expect(presence()).toBe("1");
  vi.advanceTimersByTime(2_000);
  expect(presence()).toBe("idle");
  document.body.dispatchEvent(new Event("pointermove", { bubbles: true }));
  expect(presence()).toBe("1");
});
