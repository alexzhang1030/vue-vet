// Fixture-only module state, mirroring the zero-argument CLI helper.
let stats;

export function setStats(value) {
  stats = value;
}

export function readAt120() {
  const status = stats.status;
  const samples = stats.samples;
  if (status === "ready" && samples >= 120) return stats.frameP95;
  return 0;
}

export function readAt240() {
  const status = stats.status;
  const samples = stats.samples;
  if (status === "ready" && samples >= 240) return stats.frameP95;
  return 0;
}
