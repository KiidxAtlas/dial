import type { Job } from './engineTools';
import { formatElapsed } from './turnProgress.ts';

/** How far the jobs a paused turn waits for have got: "8 of 12 tests passed · usually about 4m 0s".
 *  Other running jobs, such as a dev server, are not what it waits for. */
export function jobWaitStatus(jobs: readonly Job[], names: readonly string[]): string {
  const waited = jobs.filter(job => job.running && names.includes(job.name));
  if (!waited.length) return '';
  if (waited.length > 1) {
    const known = waited.find(job => job.activity);
    return [`${waited.length} commands running`, known?.activity].filter(Boolean).join(' · ');
  }
  const [job] = waited, command = job.command.trim();
  return [job.activity ?? 'running', job.typical_secs && `usually about ${formatElapsed(job.typical_secs).replace(/ 0[ms]$/, '')}`,
    command.length <= 60 && !/[\r\n]/.test(command) && command].filter(Boolean).join(' · ');
}
