import { describe, expect, it } from "vitest";
import { aboutKey, alertName, isEngine } from "./alerts";

describe("alert names", () => {
  it("names the engine's own alert by its server, from the alert or its key alone", () => {
    const a = { key: "engine:engine-1", interface: "engine-1", destination: null };
    expect(isEngine(a)).toBe(true);
    expect(alertName(a)).toBe("the engine on engine-1");
    expect(alertName(aboutKey("engine:engine-1"))).toBe("the engine on engine-1");
  });

  it("still names interfaces, destinations and certificates as before", () => {
    expect(alertName(aboutKey("iface:adt-in"))).toBe("adt-in");
    expect(alertName(aboutKey("dest:adt-in/lab"))).toBe("adt-in → lab");
    expect(alertName(aboutKey("cert:empi:host:443"))).toBe("certificate of host:443 (empi)");
    expect(isEngine({ key: "iface:engine:x" })).toBe(false);
  });
});
