import { expect, test } from "bun:test"
import { join } from "node:path"

type Job = { needs?: string | string[] }

test("the report of a dispatched run waits for every other job", async () => {
  const workflow = Bun.YAML.parse(await Bun.file(join(import.meta.dir, "../workflows/ci.yml")).text()) as { jobs: Record<string, Job> }
  const { "dispatch-report": report, ...others } = workflow.jobs
  // a job it does not wait for may still run, and would be reported as failed
  expect([report!.needs].flat().toSorted()).toEqual(Object.keys(others).toSorted())
})
