import assert from "node:assert/strict";
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { localReader, production } from "./fps-drops.mjs";

const start = Date.UTC(2026, 11, 18, 23, 59, 59);
function record(at, props = {}) {
  return JSON.stringify({
    at, event: "app_fps_drop", uuid: "secret-id", distinct_id: "private",
    properties: {
      activity: "profile_swipe", window_kind: "main", fps_source: "displayed", fps: 60, target_hz: 120,
      frame_gap_us: 16667, work_us: 4567, missed_refreshes: 1, title: "secret", url: "https://private.example", ...props,
    },
  }) + "\n";
}

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "ardia-fps-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const dir = join(root, "local");
  const lines = [];
  let now = start;
  return {
    dir, file: join(dir, "2026-12-18.jsonl"), lines,
    reader: () => localReader(dir, (line) => lines.push(line), () => now),
    advance: (ms) => { now += ms; },
  };
}

test("a missing directory is never created and an incomplete first event waits for its newline", (t) => {
  const { dir, file, reader, lines } = fixture(t);
  const scan = reader();
  assert.equal(existsSync(dir), false);
  mkdirSync(dir);
  const line = record(start);
  writeFileSync(file, line.slice(0, -1));
  scan();
  assert.deepEqual(lines, []);
  appendFileSync(file, "\n");
  scan();
  scan();
  assert.deepEqual(lines, ["23:59:59.000Z  profile_swipe main displayed  60.0 FPS / 120 Hz  gap 16.67 ms  work 4.57 ms  missed 1"]);
  assert.equal(readFileSync(file, "utf8"), line);
});

test("local reads skip history, malformed rows and arbitrary context while keeping same-time drops", (t) => {
  const { dir, file, reader, lines } = fixture(t);
  mkdirSync(dir);
  writeFileSync(file, record(start));
  const scan = reader();
  appendFileSync(file, 'null\n{"event":"app_fps_drop"\n' + record(start).replace("app_fps_drop", "app_freeze"));
  for (const props of [
    { activity: "secret" }, { fps_source: "secret" }, { window_kind: "secret" }, { fps: "secret" },
    { target_hz: null }, { work_us: -2 }, { frame_gap_us: 1.2 }, { missed_refreshes: 0 },
  ]) appendFileSync(file, record(start, props));
  appendFileSync(file, record(start, { activity: "tab_drag", fps_source: "submitted" }) + record(start, { activity: "scroll" }));
  scan();
  assert.equal(lines.length, 2);
  assert.match(lines[0], /tab_drag main submitted/);
  assert.match(lines[1], /scroll main displayed/);
  assert.doesNotMatch(lines.join(" "), /secret|private|https/);
});

test("atomic retention, in-place truncation and a UTC rollover deliver new drops once", (t) => {
  const { dir, file, reader, lines, advance } = fixture(t);
  const scan = reader();
  mkdirSync(dir);
  writeFileSync(file, record(start));
  scan();
  advance(1);
  writeFileSync(file + ".tmp", record(start) + record(start + 1));
  renameSync(file + ".tmp", file);
  scan();
  advance(1);
  writeFileSync(file, record(start + 2));
  scan();
  advance(998);
  appendFileSync(file, record(start + 3));
  writeFileSync(join(dir, "2026-12-19.jsonl"), record(start + 1000));
  scan();
  scan();
  assert.deepEqual(lines.map((s) => s.slice(0, 13)), ["23:59:59.000Z", "23:59:59.001Z", "23:59:59.002Z", "23:59:59.003Z", "00:00:00.000Z"]);
});

test("production uses one bounded aggregate query and displays only validated metrics", async () => {
  let calls = 0;
  const output = await production(async (sql) => {
    calls++;
    assert.match(sql, /^SELECT /);
    assert.match(sql, /event = 'app_fps_drop'.*INTERVAL 1 HOUR/);
    assert.match(sql, /source = 'ardia-app'.*'production'/);
    assert.doesNotMatch(sql, /distinct_id|uuid|url|title/i);
    return [
      ["animation", "settings", "submitted", 60, "15", 30, 33333, 5100],
      ["secret", "main", "displayed", 120, "10", 60, 16667, 1234],
      ["scroll", "main", "displayed", 120, "secret", 60, 16667, 1234],
    ];
  });
  assert.equal(calls, 1);
  assert.match(output, /animation settings submitted 60 Hz  15 drops  median 30.0 FPS  p95 gap 33.33 ms  p95 work 5.10 ms/);
  assert.doesNotMatch(output, /secret/);
  assert.match(await production(async () => []), /No production FPS drops/);
});
