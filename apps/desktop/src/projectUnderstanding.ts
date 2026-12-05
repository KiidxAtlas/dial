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
  saved_findings: number;
  architecture?: {
    summary: string;
    components: { area: string; status: string; representative_files: string[] }[];
    gaps: string[];
  };
}
