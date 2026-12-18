#!/usr/bin/env node
import { closeSync, constants, fstatSync, openSync, readSync, watch } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { clickhouse } from "./telemetry-env.mjs";

const usage = `node scripts/fps-drops.mjs [--data-dir DIR]
Follow new local FPS drops from an instrumented build with usage sharing enabled.
Defaults to ARDIA_DATA_DIR or the installed app. Press Ctrl+C to stop.

node scripts/fps-drops.mjs --prod
Show one aggregate report of recorded drops in production over the past hour.`;

const activities = ["profile_swipe", "tab_drag", "scroll", "animation"];
const windows = ["main", "settings", "onboarding", "little"];
const sources = ["displayed", "submitted"];
const known = (activity, window, source) => activities.includes(activity) && windows.includes(window) && sources.includes(source);
const ms = (us) => (us / 1000).toFixed(2);
const day = (at) => new Date(at).toISOString().slice(0, 10);

function dataDir() {
  if (process.env.ARDIA_DATA_DIR) return process.env.ARDIA_DATA_DIR;
  if (process.platform === "darwin") return join(homedir(), "Library/Application Support/com.ardia.browser");
  if (process.platform === "win32") return join(process.env.LOCALAPPDATA || join(homedir(), "AppData/Local"), "Ardia");
  return join(process.env.XDG_DATA_HOME || join(homedir(), ".local/share"), "ardia-gpui");
}

function drop(line) {
  if (!line.includes('"app_fps_drop"') || line.length > 256000) return;
  let row;
  try { row = JSON.parse(line); } catch { return; }
  if (row?.event !== "app_fps_drop" || !Number.isSafeInteger(row.at)) return;
  const { activity, window_kind, fps_source, target_hz, fps, frame_gap_us, work_us, missed_refreshes } = row.properties ?? {};
  if (!known(activity, window_kind, fps_source)) return;
  if (![target_hz, fps].every((n) => Number.isFinite(n) && n > 0 && n <= 1000)) return;
  if (![frame_gap_us, work_us, missed_refreshes].every(Number.isSafeInteger)
    || frame_gap_us <= 0 || frame_gap_us > 2000000 || work_us < 0 || missed_refreshes < 1) return;
  return {
    at: row.at,
    text: `${activity} ${window_kind} ${fps_source}  ${fps.toFixed(1)} FPS / ${target_hz} Hz  gap ${ms(frame_gap_us)} ms  work ${ms(work_us)} ms  missed ${missed_refreshes}`,
  };
}

export function localReader(dir, emit, clock = Date.now) {
  const start = clock();
  const files = new Map();
  let initial = true;
  function scan() {
    const now = clock();
    const yesterday = day(now - 86400000);
    for (const name of files.keys()) if (name < yesterday) files.delete(name);
    for (const name of [yesterday, day(now)]) {
      if (name < day(start)) continue;
      let fd;
      try {
        fd = openSync(join(dir, `${name}.jsonl`), constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
        const stat = fstatSync(fd);
        if (!stat.isFile()) continue;
        const { ino, dev, size, mtimeMs } = stat;
        const prev = files.get(name);
        const same = prev?.ino === ino && prev.dev === dev;
        if (same && size === prev.size && mtimeMs === prev.mtimeMs) continue;
        const append = same && size > prev.size;
        const offset = initial ? size : append ? prev.offset : 0;
        const floor = append ? start - 1 : prev?.last ?? start - 1;
        let last = prev?.last ?? start - 1;
        const from = Math.max(offset, size - 8 * 1024 * 1024);
        const bytes = Buffer.allocUnsafe(size - from);
        const end = bytes.subarray(0, readSync(fd, bytes, 0, bytes.length, from)).lastIndexOf(10) + 1;
        for (const line of bytes.toString("utf8", 0, end).split("\n")) {
          const record = drop(line);
          if (!record || record.at <= floor || record.at > clock()) continue;
          last = Math.max(last, record.at);
          emit(`${new Date(record.at).toISOString().slice(11, 23)}Z  ${record.text}`);
        }
        files.set(name, { ino, dev, size, mtimeMs, offset: from + end, last });
      } catch (error) {
        if (error.code !== "ENOENT") throw error;
      } finally {
        if (fd !== undefined) closeSync(fd);
      }
    }
    initial = false;
  }
  scan();
  return scan;
}

function follow(root) {
  const dir = join(root, "Telemetry/local");
  const scan = localReader(dir, console.log);
  let watcher;
  function tick() {
    try {
      scan();
      watcher ??= watch(dir, tick).on("error", () => { watcher = undefined; });
    } catch (error) {
      if (error.code !== "ENOENT") {
        console.error("Could not read local telemetry. Check the data directory and permissions.");
        process.exit(1);
      }
    }
  }
  tick();
  setInterval(tick, 1000);
  console.error("Following new local FPS drops. Requires usage sharing and a build with FPS reporting. Ctrl+C stops.");
}

export async function production(query = clickhouse) {
  const rows = await query(`SELECT properties['activity'], properties['window_kind'], properties['fps_source'],
    round(toFloat64OrNull(properties['target_hz'])) AS hz, count(),
    median(toFloat64OrNull(properties['fps'])), quantile(0.95)(toFloat64OrNull(properties['frame_gap_us'])),
    quantile(0.95)(toFloat64OrNull(properties['work_us']))
    FROM telemetry.events WHERE event = 'app_fps_drop' AND timestamp >= now() - INTERVAL 1 HOUR AND timestamp < now()
    AND source = 'ardia-app' AND properties['$environment'] = 'production'
    AND properties['activity'] IN ('${activities.join("','")}') AND properties['fps_source'] IN ('${sources.join("','")}')
    AND properties['window_kind'] IN ('${windows.join("','")}') AND hz BETWEEN 10 AND 1000
    GROUP BY 1, 2, 3, hz ORDER BY count() DESC LIMIT 50`);
  const lines = [];
  for (const [activity, window, source, hz, count, fps, gap, work] of rows) {
    if (!known(activity, window, source) || ![hz, Number(count), fps, gap, work].every(Number.isFinite)) continue;
    lines.push(`${activity} ${window} ${source} ${hz} Hz  ${Number(count)} drops  median ${fps.toFixed(1)} FPS  p95 gap ${ms(gap)} ms  p95 work ${ms(work)} ms`);
  }
  return lines.length ? ["Recorded production drops over the last hour", ...lines].join("\n") : "No production FPS drops recorded in the last hour.";
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  try {
    if (!args.length) follow(dataDir());
    else if (args.length === 2 && args[0] === "--data-dir" && args[1] && !args[1].startsWith("-")) follow(args[1]);
    else if (args.length === 1 && args[0] === "--prod") console.log(await production());
    else if (args.length === 1 && ["--help", "-h"].includes(args[0])) console.log(usage);
    else { console.error(usage); process.exitCode = 2; }
  } catch {
    console.error(args[0] === "--prod" ? "Could not read production telemetry. Check telemetry.env and connectivity." : "Could not read local telemetry. Check the data directory and permissions.");
    process.exitCode = 1;
  }
}
