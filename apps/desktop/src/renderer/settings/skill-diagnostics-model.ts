import { record } from '../record-utils';

// WHY: Caps rendered findings per skill scan so malformed or noisy payloads cannot freeze the settings dialog.
export const MAX_DIAGNOSTICS_FINDINGS = 200;

// WHY: Caps rendered fail-closed scanner error lines per skill scan.
export const MAX_DIAGNOSTICS_ERRORS = 50;

// WHY: Bounds individual diagnostic text fields (message, remediation, evidence, file) to 2000 chars.
export const MAX_DIAGNOSTIC_TEXT_CHARS = 2000;

export const SKILL_SCAN_SEVERITIES = ['CRITICAL', 'HIGH', 'MEDIUM', 'LOW'] as const;
export type SkillScanSeverity = (typeof SKILL_SCAN_SEVERITIES)[number];

export interface SkillScanFinding {
  readonly ruleId: string;
  readonly severity: SkillScanSeverity;
  readonly file?: string;
  readonly line?: number;
  readonly message: string;
  readonly remediation: string;
  readonly evidence?: string;
}

export interface SkillScanResult {
  readonly findings: readonly SkillScanFinding[];
  readonly blocked: boolean;
  readonly scannerErrors: readonly string[];
  readonly truncatedFindings: number;
  readonly truncatedErrors: number;
}

export interface BlockedSkillEntry {
  readonly name: string;
  readonly sourceKey: string;
  readonly path?: string;
  readonly scan: SkillScanResult;
}

export type SkillScanSeverityCounts = Readonly<Record<SkillScanSeverity, number>>;

export type SkillScanStatus =
  | { readonly kind: 'blocked'; readonly blockingCount: number; readonly errorCount: number }
  | { readonly kind: 'warnings'; readonly totalCount: number; readonly highest: SkillScanSeverity }
  | { readonly kind: 'clean' };

function assertNever(value: never): never {
  throw new Error(`Unexpected variant: ${String(value)}`);
}

const SEVERITY_RANK: Readonly<Record<SkillScanSeverity, number>> = {
  CRITICAL: 0,
  HIGH: 1,
  MEDIUM: 2,
  LOW: 3,
};

export function parseSkillScanSeverity(raw: unknown): SkillScanSeverity | null {
  if (typeof raw !== 'string') return null;
  switch (raw.trim().toUpperCase()) {
    case 'CRITICAL':
      return 'CRITICAL';
    case 'HIGH':
      return 'HIGH';
    case 'MEDIUM':
      return 'MEDIUM';
    case 'LOW':
      return 'LOW';
    default:
      return null;
  }
}

export function severityTone(severity: SkillScanSeverity): 'danger' | 'warn' | 'muted' {
  switch (severity) {
    case 'CRITICAL':
      return 'danger';
    case 'HIGH':
    case 'MEDIUM':
      return 'warn';
    case 'LOW':
      return 'muted';
    default:
      return assertNever(severity);
  }
}

function clampText(raw: unknown, maxChars = MAX_DIAGNOSTIC_TEXT_CHARS): string {
  if (typeof raw !== 'string') return '';
  const trimmed = raw.trim();
  if (trimmed.length <= maxChars) return trimmed;
  return `${trimmed.slice(0, Math.max(1, maxChars - 1))}…`;
}

function parseFinding(raw: unknown): SkillScanFinding | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const entry = raw as Record<string, unknown>;
  const ruleId = clampText(entry.ruleId ?? entry.rule_id, 120);
  const severity = parseSkillScanSeverity(entry.severity);
  const message = clampText(entry.message);
  const remediation = clampText(entry.remediation);
  if (!ruleId || !severity || !message) return null;
  const file = clampText(entry.file, 512) || undefined;
  const lineNum = typeof entry.line === 'number' && Number.isInteger(entry.line) && entry.line > 0 ? entry.line : undefined;
  const rawEvidence = clampText(entry.evidence, 512);
  // Defense-in-depth redaction in case an upstream payload omitted secret redaction.
  const evidence = rawEvidence ? (ruleId.startsWith('secret-') ? '[redacted]' : rawEvidence) : undefined;
  return {
    ruleId,
    severity,
    ...(file ? { file } : {}),
    ...(lineNum !== undefined ? { line: lineNum } : {}),
    message,
    remediation,
    ...(evidence ? { evidence } : {}),
  };
}

/** Normalizes a Rust `skillscan::ScanResult` (snake_case) or JS camelCase scan object fail-closed. */
export function parseSkillScanResult(raw: unknown): SkillScanResult | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  const hasKnownShape =
    Array.isArray(obj.findings) ||
    typeof obj.blocked === 'boolean' ||
    Array.isArray(obj.scannerErrors) ||
    Array.isArray(obj.scanner_errors);
  if (!hasKnownShape) return null;

  const rawFindings = Array.isArray(obj.findings) ? obj.findings : [];
  const truncatedFindings = Math.max(0, rawFindings.length - MAX_DIAGNOSTICS_FINDINGS);
  const parsedFindings: SkillScanFinding[] = [];
  for (const item of rawFindings.slice(0, MAX_DIAGNOSTICS_FINDINGS)) {
    const finding = parseFinding(item);
    if (finding) parsedFindings.push(finding);
  }
  parsedFindings.sort((a, b) => {
    const rankDiff = SEVERITY_RANK[a.severity] - SEVERITY_RANK[b.severity];
    if (rankDiff !== 0) return rankDiff;
    const ruleDiff = a.ruleId.localeCompare(b.ruleId, 'en');
    if (ruleDiff !== 0) return ruleDiff;
    const fileDiff = (a.file ?? '').localeCompare(b.file ?? '', 'en');
    if (fileDiff !== 0) return fileDiff;
    return (a.line ?? 0) - (b.line ?? 0);
  });

  const rawErrors = Array.isArray(obj.scannerErrors)
    ? obj.scannerErrors
    : Array.isArray(obj.scanner_errors)
      ? obj.scanner_errors
      : [];
  const truncatedErrors = Math.max(0, rawErrors.length - MAX_DIAGNOSTICS_ERRORS);
  const scannerErrors = rawErrors
    .slice(0, MAX_DIAGNOSTICS_ERRORS)
    .map((entry) => clampText(entry))
    .filter(Boolean);

  // Fail-closed: blocked whenever explicitly flagged, any scanner error occurred, or any CRITICAL finding exists.
  const blocked =
    obj.blocked === true ||
    scannerErrors.length > 0 ||
    parsedFindings.some((finding) => finding.severity === 'CRITICAL');

  return {
    findings: parsedFindings,
    blocked,
    scannerErrors,
    truncatedFindings,
    truncatedErrors,
  };
}

/** Extracts an optional `SkillScanResult` attached to a `skillsStatus` skill record. */
export function extractSkillScan(skill: Record<string, unknown> | null | undefined): SkillScanResult | null {
  if (!skill) return null;
  for (const key of ['skillScan', 'skillscan', 'scanResult', 'scan_result', 'diagnostics'] as const) {
    const parsed = parseSkillScanResult(skill[key]);
    if (parsed) return parsed;
  }
  return null;
}

/** Extracts optional top-level `blockedSkills` entries reported by `skillsStatus`. */
export function extractBlockedSkills(status: unknown): BlockedSkillEntry[] {
  const data = record(status);
  const raw = Array.isArray(data.blockedSkills)
    ? data.blockedSkills
    : Array.isArray(data.blocked_skills)
      ? data.blocked_skills
      : [];
  const out: BlockedSkillEntry[] = [];
  for (const entry of raw.slice(0, MAX_DIAGNOSTICS_FINDINGS)) {
    const row = record(entry);
    const name = clampText(row.name, 128);
    const scan = extractSkillScan(row) ?? parseSkillScanResult(row);
    if (!name || !scan) continue;
    const sourceKey = clampText(row.sourceKey ?? row.source_key ?? row.source, 128) || 'global';
    const path = clampText(row.path ?? row.dir, 512) || undefined;
    out.push({ name, sourceKey, ...(path ? { path } : {}), scan });
  }
  return out;
}

export function countBySeverity(findings: readonly SkillScanFinding[]): SkillScanSeverityCounts {
  let critical = 0;
  let high = 0;
  let medium = 0;
  let low = 0;
  for (const finding of findings) {
    switch (finding.severity) {
      case 'CRITICAL':
        critical += 1;
        break;
      case 'HIGH':
        high += 1;
        break;
      case 'MEDIUM':
        medium += 1;
        break;
      case 'LOW':
        low += 1;
        break;
      default:
        assertNever(finding.severity);
    }
  }
  return { CRITICAL: critical, HIGH: high, MEDIUM: medium, LOW: low };
}

export function classifySkillScanStatus(scan: SkillScanResult): SkillScanStatus {
  const blockingCount = scan.findings.filter((finding) => finding.severity === 'CRITICAL').length;
  const errorCount = scan.scannerErrors.length;
  if (scan.blocked || blockingCount > 0 || errorCount > 0) {
    return { kind: 'blocked', blockingCount, errorCount };
  }
  if (scan.findings.length > 0) {
    return { kind: 'warnings', totalCount: scan.findings.length, highest: scan.findings[0].severity };
  }
  return { kind: 'clean' };
}

export function formatFindingLocation(finding: SkillScanFinding): string {
  if (!finding.file) return '';
  return finding.line !== undefined ? `${finding.file}:${finding.line}` : finding.file;
}
