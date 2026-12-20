// Whether the job queue served the projects fairly (CL-NFR-15). `jobs` are finished jobs with
// `project`, `createdAt` and `startedAt`; project 0 submitted a burst before the others arrived.
//
// Unfair means that the late, small projects waited for the burst: the last of their jobs started
// after every burst job and was overtaken by more than half of them.
export function isFair(jobs) {
  const burst = jobs.filter((j) => j.project === 0);
  const last = jobs.filter((j) => j.project !== 0).reduce((a, b) => (a.startedAt > b.startedAt ? a : b));
  const overtaken = burst.filter((b) => b.startedAt > last.createdAt && b.startedAt < last.startedAt).length;
  return last.startedAt <= Math.max(...burst.map((j) => j.startedAt)) || overtaken <= burst.length / 2;
}
