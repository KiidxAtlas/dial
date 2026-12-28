// The text of Settings › Updates › Copy diagnostics: Desktop's own facts, then the engine's report.
import { engineTooOld } from './integrations';
import { readable } from './engineTools';

/** Replace home folders, whose names identify the user, in paths Desktop reports itself. */
export function hideHome(text: string): string {
  return text
    .replace(/(^|[^\w/])\/(?:Users|home)\/[^/\s"'`)]+/g, '$1~')
    .replace(/\b[A-Za-z]:\\Users\\[^\\\s"'`)]+/g, '~');
}

/** `engine` asks for `diagnostic_report`, already redacted; `null` when no engine is running. */
export async function diagnosticReport(desktop: string[], engine: (() => Promise<{ text: string }>) | null): Promise<string> {
  let section: string;
  if (!engine) section = 'Engine report: open a project to include it';
  else {
    try {
      section = (await engine()).text;
    } catch (error) {
      section = `Engine report unavailable: ${engineTooOld(error) ? 'update the Dial engine to include it' : hideHome(readable(error))}`;
    }
  }
  return `${hideHome(desktop.join('\n'))}\n\n${section}`;
}
