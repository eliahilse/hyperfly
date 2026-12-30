import { expect, test } from "bun:test";
import { runInNewContext } from "node:vm";
import { z } from "zod";
import { HyperflyError, messageOf } from "../src/errors.js";

const isError = (Error as { isError?: (value: unknown) => boolean }).isError;

/** Runs fn against a fresh copy of the module loaded where the runtime has no Error.isError. */
async function withoutIsError(fn: (errors: typeof import("../src/errors.js")) => void) {
  const descriptor = Object.getOwnPropertyDescriptor(Error, "isError");
  try {
    Object.defineProperty(Error, "isError", { value: undefined, configurable: true });
    const modulePath = "../src/errors.ts?without-native-brand";
    fn(await import(modulePath) as typeof import("../src/errors.js"));
  } finally {
    if (descriptor) Object.defineProperty(Error, "isError", descriptor);
    else Reflect.deleteProperty(Error, "isError");
  }
}

function unreadable() {
  const trap = () => { throw new Error("must not escape"); };
  const revoked = Proxy.revocable(new Error("hidden"), {});
  revoked.revoke();
  const accessor = new Error();
  Object.defineProperty(accessor, "message", { get: trap });
  return [
    new Proxy(new Error("hidden"), { get: trap, getPrototypeOf: trap, getOwnPropertyDescriptor: trap }),
    revoked.proxy, accessor, { message: "hidden", toString: trap }, null, undefined, 42,
  ];
}

test("library messages and strings are read without inspecting the value, and proxies are never trapped", () => {
  let reads = 0;
  const trap = () => { reads++; throw new Error("must not inspect"); };
  const proxy = new Proxy(new Error("hidden"), { get: trap, getPrototypeOf: trap, getOwnPropertyDescriptor: trap });
  const branded = new HyperflyError("options", "original");
  Object.defineProperty(branded, "message", { get: trap });
  if (isError) expect(messageOf(proxy, "fallback")).toBe("fallback");
  expect(messageOf(branded, "fallback")).toBe("original");
  expect(messageOf("plain message", "fallback")).toBe("plain message");
  expect(reads).toBe(0);
});

test("values without a readable message give the fallback", async () => {
  for (const value of unreadable()) expect(messageOf(value, "fallback")).toBe("fallback");
  await withoutIsError((errors) => {
    for (const value of unreadable()) expect(errors.messageOf(value, "fallback")).toBe("fallback");
  });
});

test("real errors keep their message with and without Error.isError", async () => {
  const computed = new Error();
  Object.defineProperty(computed, "message", { get: () => "computed message" });
  const zodError = z.string().safeParse(1).error!;
  const errorsToRead = [new SyntaxError("invalid JSON"), computed];
  for (const error of [...errorsToRead, zodError, runInNewContext('new SyntaxError("foreign JSON")') as Error]) {
    if (isError) expect(messageOf(error, "fallback")).toBe(error.message);
  }
  await withoutIsError((errors) => {
    for (const error of errorsToRead) expect(errors.messageOf(error, "fallback")).toBe(error.message);
    expect(errors.messageOf(new errors.HyperflyError("json", "library message"), "fallback")).toBe("library message");
  });
});
