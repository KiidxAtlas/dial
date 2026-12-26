// Saved report returned by `project_understanding` (the same shape as `dial understanding --json`).
export interface UnderstandingSource { path: string; digest: string }

export interface UnderstandingSection {
  id: string;
  kind: string;
  title: string;
  summary: string;
  status?: string | null;
  source_status?: string;
  behavior_status?: string;
  sources?: UnderstandingSource[];
  missing_sources?: number;
  invalidation_reason?: string | null;
}

export interface UnderstandingFinding {
  topic: string;
  summary: string;
  status: string;
  source_status: string;
  behavior_status: string;
  sources: UnderstandingSource[];
}

export interface UnderstandingFile {
  path: string;
  outline: string;
  status: string;
}

export interface ProjectUnderstandingReport {
  synthesis: {
    status: string;
    partial?: boolean;
    indexed_files?: number;
    supplied_files?: number;
    sections: UnderstandingSection[];
    unknowns: string[];
  };
  findings: UnderstandingFinding[];
  files: UnderstandingFile[];
  coverage_partial: boolean;
  indexed_files: number;
  /** Files the source map could hold. Older engines and maps not refreshed since omit it. */
  source_files?: number | null;
  symbol_index?: { files: number; declarations: number; complete: boolean } | null;
  saved_findings: number;
  architecture?: {
    summary: string;
    components: { area: string; status: string; representative_files: string[] }[];
    gaps: string[];
    relationships?: { path: string; line: number; declaration: string; status: string }[];
  };
}

// A source can be unchanged while a dependency or the scope of a claim has changed.
// Never infer a fresh claim from its citations, or treat unverified behavior as stale.
export function needsReview(entry: {
  status?: string | null;
  sourceStatus?: string;
  invalidation?: string | null;
  missingSources?: number;
}): boolean {
  return entry.status !== 'fresh' || !!entry.invalidation || !!entry.missingSources ||
    (entry.sourceStatus != null && !['unchanged', 'fresh'].includes(entry.sourceStatus));
}

export function citesPath(entry: { path?: string; sources?: UnderstandingSource[] }, path: string): boolean {
  return entry.path === path || !!entry.sources?.some(source => source.path === path);
}

// Count records, not mentions. A shared citation suggests what to inspect, not a dependency.
export function reviewPaths(records: (Parameters<typeof needsReview>[0] & Parameters<typeof citesPath>[0])[]) {
  const paths = new Map<string, { path: string; citations: number; review: number }>();
  for (const record of records) {
    const sources = record.path ? [record.path] : new Set(record.sources?.map(s => s.path));
    for (const path of sources) {
      const item = paths.get(path) ?? { path, citations: 0, review: 0 };
      if (!record.path) item.citations++;
      if (needsReview(record)) item.review++;
      paths.set(path, item);
    }
  }
  return [...paths.values()].sort((a, b) => b.review - a.review || b.citations - a.citations);
}

export interface ImpactHint {
  changedPath: string;
  components: string[];
  citingFindings: string[];
  citingSections: string[];
  needsReviewCount: number;
}

/** Match changed paths against recorded project understanding citations and components.
 *  Strictly evidence-backed: only reports recorded citations, never guesses unrecorded dependencies. */
export function impactHints(report: ProjectUnderstandingReport, changedPaths: readonly string[]): ImpactHint[] {
  const unique = [...new Set(changedPaths.filter(Boolean))];
  const hints: ImpactHint[] = [];
  for (const changedPath of unique) {
    const components = (report.architecture?.components ?? [])
      .filter(c => c.representative_files.includes(changedPath))
      .map(c => c.area);
    const matchingFindings = report.findings.filter(f => citesPath(f, changedPath));
    const matchingSections = report.synthesis.sections.filter(s => citesPath(s, changedPath));
    const matchingFiles = report.files.filter(f => f.path === changedPath);
    const needsReviewCount =
      matchingFindings.filter(f => needsReview({ status: f.status, sourceStatus: f.source_status })).length +
      matchingSections.filter(s => needsReview({
        status: s.status,
        sourceStatus: s.source_status,
        invalidation: s.invalidation_reason,
        missingSources: s.missing_sources,
      })).length +
      matchingFiles.filter(f => needsReview({ status: f.status })).length;
    if (components.length || matchingFindings.length || matchingSections.length || needsReviewCount > 0) {
      hints.push({
        changedPath,
        components,
        citingFindings: matchingFindings.map(f => f.topic),
        citingSections: matchingSections.map(s => s.title),
        needsReviewCount,
      });
    }
  }
  return hints;
}
