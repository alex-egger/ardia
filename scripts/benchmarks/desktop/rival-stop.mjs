import { constants } from "node:os";

export function stopApps(apps, { termMs = 15_000, killMs = 5_000, pollMs = 200 } = {}) {
  const pids = () => [...apps].flatMap((app) => app.ownPids().map((p) => p.pid));
  const sleeper = new Int32Array(new SharedArrayBuffer(4));
  let remaining = pids();
  for (const [signal, ms] of [["SIGTERM", termMs], ["SIGKILL", killMs]]) {
    for (const pid of remaining) try {
      process.kill(pid, signal);
    } catch {}
    const deadline = performance.now() + ms;
    while (remaining.length && performance.now() < deadline) {
      Atomics.wait(sleeper, 0, 0, Math.min(pollMs, deadline - performance.now()));
      remaining = pids();
    }
  }
  return remaining;
}

export function onCancel(stop) {
  let stopping = false;
  for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"])
    process.on(signal, () => {
      if (stopping) return;
      stopping = true;
      try {
        stop(signal);
      } finally {
        process.exit(128 + constants.signals[signal]);
      }
    });
}
