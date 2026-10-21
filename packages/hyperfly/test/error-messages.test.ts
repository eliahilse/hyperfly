import { expect, test } from "bun:test";
import { runInNewContext } from "node:vm";
import { z } from "zod";
import { HyperflyError, messageOf } from "../src/errors.js";

const isError = (Error as { isError?: (value: unknown) => boolean }).isError;

test("caught messages never inspect unbranded objects, proxies or accessors", () => {
  let reads = 0;
  const trap = () => { reads++; throw new Error("must not inspect"); };
  const proxy = new Proxy(new Error("hidden"), { get: trap, getPrototypeOf: trap, getOwnPropertyDescriptor: trap });
  const revoked = Proxy.revocable(new Error("hidden"), {});
  revoked.revoke();
  const accessor = new Error();
  Object.defineProperty(accessor, "message", { get: trap });
  const branded = new HyperflyError("options", "original");
  Object.defineProperty(branded, "message", { get: trap });
  for (const value of [proxy, revoked.proxy, accessor, Object.create(Error.prototype), { message: "hidden", toString: trap }, null, undefined, 42]) {
    expect(messageOf(value, "fallback")).toBe("fallback");
  }
  expect(messageOf(branded, "fallback")).toBe("original");
  expect(messageOf("plain message", "fallback")).toBe("plain message");
  expect(reads).toBe(0);
});

test("preserves normal SyntaxError and ZodError messages when native branding is available", () => {
  const zodError = z.string().safeParse(1).error!;
  for (const error of [new SyntaxError("invalid JSON"), zodError, runInNewContext('new SyntaxError("foreign JSON")') as Error]) {
    expect(messageOf(error, "fallback")).toBe(isError ? error.message : "fallback");
  }
});

test("without Error.isError, only library messages and strings are inspected", async () => {
  const descriptor = Object.getOwnPropertyDescriptor(Error, "isError");
  try {
    Object.defineProperty(Error, "isError", { value: undefined, configurable: true });
    const modulePath = "../src/errors.ts?without-native-brand";
    const errors = await import(modulePath) as typeof import("../src/errors.js");
    let traps = 0;
    const proxy = new Proxy(new Error("hidden"), {
      get() { traps++; return "hidden"; },
      getPrototypeOf() { traps++; return Error.prototype; },
    });
    expect(errors.messageOf(proxy, "fallback")).toBe("fallback");
    expect(errors.messageOf(new SyntaxError("hidden"), "fallback")).toBe("fallback");
    expect(errors.messageOf(new errors.HyperflyError("json", "library message"), "fallback")).toBe("library message");
    expect(errors.messageOf("string message", "fallback")).toBe("string message");
    expect(traps).toBe(0);
  } finally {
    if (descriptor) Object.defineProperty(Error, "isError", descriptor);
    else Reflect.deleteProperty(Error, "isError");
  }
});
