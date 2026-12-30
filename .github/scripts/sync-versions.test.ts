import { describe, expect, test } from "bun:test"
import { pep440, setExactDependency, setLockVersion, setTomlVersion, tomlString } from "./sync-versions"

describe("pep440", () => {
  test("keeps a release version", () => {
    expect(pep440("1.0.0")).toBe("1.0.0")
    expect(pep440("1.2.3")).toBe("1.2.3")
  })
  test("maps alpha, beta and rc", () => {
    expect(pep440("1.0.0-alpha.0")).toBe("1.0.0a0")
    expect(pep440("1.0.0-alpha.12")).toBe("1.0.0a12")
    expect(pep440("0.1.1-beta.3")).toBe("0.1.1b3")
    expect(pep440("2.0.0-rc.1")).toBe("2.0.0rc1")
  })
  test("rejects prerelease ids PEP 440 cannot express", () => {
    expect(() => pep440("1.0.0-next.0")).toThrow("no PEP 440 equivalent")
    expect(() => pep440("1.0.0-alpha")).toThrow("expected")
    expect(() => pep440("1.0")).toThrow("expected")
  })
})

describe("setTomlVersion", () => {
  const pyproject = `[build-system]\nrequires = ["hatchling"]\n\n[project]\nname = "hyperfly"\nversion = "1.0.0a0"\n\n[tool.x]\nversion = "9"\n`
  test("replaces only the named table's version", () => {
    expect(setTomlVersion(pyproject, "project", "1.0.0a1")).toBe(pyproject.replace('version = "1.0.0a0"', 'version = "1.0.0a1"'))
  })
  test("keeps CRLF line endings", () => {
    const crlf = pyproject.replaceAll("\n", "\r\n")
    expect(setTomlVersion(crlf, "project", "1.0.0a0")).toBe(crlf)
    expect(setTomlVersion(crlf, "project", "1.0.0a1")).toBe(crlf.replace("1.0.0a0", "1.0.0a1"))
  })
  test("reads a string from the named table only", () => {
    expect(tomlString(pyproject, "project", "name")).toBe("hyperfly")
    expect(tomlString(pyproject, "tool.x", "version")).toBe("9")
    expect(() => tomlString(pyproject, "project", "readme")).toThrow("[project] has no readme")
  })
  test("is a no-op at the same version", () => expect(setTomlVersion(pyproject, "project", "1.0.0a0")).toBe(pyproject))
  test("throws without the table or its version", () => {
    expect(() => setTomlVersion(pyproject, "package", "1.0.0")).toThrow("no [package] table")
    expect(() => setTomlVersion("[package]\nname = \"x\"\n[deps]\nversion = \"1\"\n", "package", "1.0.0")).toThrow("has no version")
  })
})

describe("setLockVersion", () => {
  const lock = `[[package]]\nname = "hyperfly-core"\nversion = "0.1.0"\ndependencies = [\n "sha2",\n]\n\n[[package]]\nname = "sha2"\nversion = "0.10.9"\n`
  test("replaces the named package's version", () => {
    expect(setLockVersion(lock, "hyperfly-core", "0.1.1-alpha.0")).toBe(lock.replace('"0.1.0"', '"0.1.1-alpha.0"'))
  })
  test("handles CRLF", () => {
    const crlf = lock.replaceAll("\n", "\r\n")
    expect(setLockVersion(crlf, "hyperfly-core", "0.2.0")).toBe(crlf.replace('"0.1.0"', '"0.2.0"'))
  })
  test("throws for a missing package", () => expect(() => setLockVersion(lock, "nope", "1.0.0")).toThrow("no nope"))
})

describe("setExactDependency", () => {
  const manifest = `[package]\nname = "hyperfly-core"\nversion = "1.0.0"\n\n[dependencies]\nsha2 = { version = "0.10" }\nhyperfly-derive = { path = "derive", version = "=1.0.0", optional = true }\n`
  test("replaces only the named crate's exact version", () => {
    expect(setExactDependency(manifest, "hyperfly-derive", "1.1.0-alpha.0")).toBe(manifest.replace('"=1.0.0"', '"=1.1.0-alpha.0"'))
  })
  test("throws when the version is not exact", () => {
    expect(() => setExactDependency(manifest, "sha2", "1.0.0")).toThrow("no exact version of sha2")
  })
})
