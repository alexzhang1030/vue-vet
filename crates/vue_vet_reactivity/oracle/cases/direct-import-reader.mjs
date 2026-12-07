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

export function readArgumentAt120(input) {
  const status = input.status;
  const samples = input.samples;
  if (status === "ready" && samples >= 120) return input.frameP95;
  return 0;
}

export function readArgumentAt240(sampleState) {
  const status = sampleState.status;
  const samples = sampleState.samples;
  if (status === "ready" && samples >= 240) return sampleState.frameP95;
  return 0;
}
