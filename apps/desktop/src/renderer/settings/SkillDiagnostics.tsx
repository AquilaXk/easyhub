import { AlertTriangle, Info, ShieldAlert, ShieldCheck } from 'lucide-react';
import { useMemo, useState } from 'react';
import { t } from '../i18n';
import { ExtensionNote, ExtensionSection } from './extension-detail';
import {
  classifySkillScanStatus,
  countBySeverity,
  formatFindingLocation,
  severityTone,
  SKILL_SCAN_SEVERITIES,
  type SkillScanFinding,
  type SkillScanResult,
  type SkillScanSeverity,
} from './skill-diagnostics-model';

type SeverityFilter = 'ALL' | SkillScanSeverity;

function assertNever(value: never): never {
  throw new Error(`Unexpected variant: ${String(value)}`);
}

function severityLabel(severity: SkillScanSeverity): string {
  switch (severity) {
    case 'CRITICAL':
      return t('Critical');
    case 'HIGH':
      return t('High');
    case 'MEDIUM':
      return t('Medium');
    case 'LOW':
      return t('Low');
    default:
      return assertNever(severity);
  }
}

function FindingSeverityIcon({ severity }: { severity: SkillScanSeverity }) {
  switch (severity) {
    case 'CRITICAL':
      return <ShieldAlert size={14} aria-hidden="true" />;
    case 'HIGH':
    case 'MEDIUM':
      return <AlertTriangle size={14} aria-hidden="true" />;
    case 'LOW':
      return <Info size={14} aria-hidden="true" />;
    default:
      return assertNever(severity);
  }
}

function FindingRow({ finding }: { finding: SkillScanFinding }) {
  const location = formatFindingLocation(finding);
  const tone = severityTone(finding.severity);
  return (
    <li className="skill-diag-finding" data-severity={finding.severity} data-tone={tone}>
      <div className="skill-diag-finding-head">
        <span className="skill-diag-badge" data-severity={finding.severity} data-tone={tone}>
          <FindingSeverityIcon severity={finding.severity} />
          <span>{severityLabel(finding.severity)}</span>
        </span>
        <code className="skill-diag-rule">{finding.ruleId}</code>
        {location ? <span className="skill-diag-location">{location}</span> : null}
      </div>
      <p className="skill-diag-message">{finding.message}</p>
      {finding.remediation ? (
        <p className="skill-diag-remediation">
          <strong>{t('Remediation')}:</strong> {finding.remediation}
        </p>
      ) : null}
      {finding.evidence ? (
        <code className="skill-diag-evidence" aria-label={t('Matched evidence')}>
          {finding.evidence}
        </code>
      ) : null}
    </li>
  );
}

/** Static `skillscan` security diagnostics panel for the EasyHub Skills settings and detail views. */
export function SkillDiagnostics({
  scan,
  skillName,
  collapsible = false,
}: {
  scan: SkillScanResult;
  skillName?: string;
  collapsible?: boolean;
}) {
  const [filter, setFilter] = useState<SeverityFilter>('ALL');
  const status = useMemo(() => classifySkillScanStatus(scan), [scan]);
  const counts = useMemo(() => countBySeverity(scan.findings), [scan.findings]);
  const activeSeverities = useMemo(
    () => SKILL_SCAN_SEVERITIES.filter((severity) => counts[severity] > 0),
    [counts]
  );
  // Reset an active severity filter cleanly if the incoming scan no longer has findings at that severity.
  const activeFilter: SeverityFilter = filter === 'ALL' || counts[filter] > 0 ? filter : 'ALL';
  const visibleFindings = useMemo(
    () => (activeFilter === 'ALL' ? scan.findings : scan.findings.filter((finding) => finding.severity === activeFilter)),
    [activeFilter, scan.findings]
  );

  let statusTone: 'danger' | 'warn' | 'ok';
  let statusHeading: string;
  let statusSummary: string;
  switch (status.kind) {
    case 'blocked':
      statusTone = 'danger';
      statusHeading = t('Blocked by security scan');
      if (status.blockingCount > 0 && status.errorCount > 0) {
        statusSummary = t('{{blocking}} critical finding(s) and {{errors}} scanner error(s) prevented this skill from loading.', {
          blocking: status.blockingCount,
          errors: status.errorCount,
        });
      } else if (status.blockingCount > 0) {
        statusSummary = t('{{count}} critical finding(s) prevented this skill from loading.', {
          count: status.blockingCount,
        });
      } else if (status.errorCount > 0) {
        statusSummary = t('{{count}} scanner error(s) prevented full verification (fail-closed).', {
          count: status.errorCount,
        });
      } else {
        statusSummary = t('This skill was blocked by static security policy.');
      }
      break;
    case 'warnings':
      statusTone = 'warn';
      statusHeading = t('Security warnings detected');
      statusSummary = t('{{count}} non-blocking finding(s) detected. Review before enabling.', {
        count: status.totalCount,
      });
      break;
    case 'clean':
      statusTone = 'ok';
      statusHeading = t('Security scan passed');
      statusSummary = t('No static security findings detected.');
      break;
    default:
      assertNever(status);
  }

  return (
    <ExtensionSection
      title={skillName ? t('Security diagnostics · {{name}}', { name: skillName }) : t('Security diagnostics')}
      count={scan.findings.length + scan.scannerErrors.length}
      collapsible={collapsible}
      defaultOpen={status.kind === 'blocked'}
      dataAttributes={{ 'data-skill-diagnostics': status.kind }}
    >
      <div
        className="skill-diag-banner"
        data-tone={statusTone}
        role={status.kind === 'blocked' ? 'alert' : 'status'}
      >
        <span className="skill-diag-banner-icon" aria-hidden="true">
          {status.kind === 'blocked' ? (
            <ShieldAlert size={16} />
          ) : status.kind === 'warnings' ? (
            <AlertTriangle size={16} />
          ) : (
            <ShieldCheck size={16} />
          )}
        </span>
        <div className="skill-diag-banner-copy">
          <strong>{statusHeading}</strong>
          <p>{statusSummary}</p>
        </div>
      </div>

      {scan.scannerErrors.length > 0 && (
        <div className="skill-diag-errors" role="alert">
          <div className="skill-diag-errors-title">{t('Scanner errors')}</div>
          <ul>
            {scan.scannerErrors.map((err, index) => (
              // biome-ignore lint/suspicious/noArrayIndexKey: ordered scanner errors may repeat messages
              <li key={index}>{err}</li>
            ))}
          </ul>
          {scan.truncatedErrors > 0 && (
            <ExtensionNote tone="danger">
              {t('{{count}} additional scanner error(s) omitted.', { count: scan.truncatedErrors })}
            </ExtensionNote>
          )}
        </div>
      )}

      {scan.findings.length > 0 && (
        <>
          <div
            className="skill-diag-summary"
            role="group"
            aria-label={t('Filter diagnostics by severity')}
          >
            <button
              type="button"
              className="skill-diag-filter-chip"
              aria-pressed={activeFilter === 'ALL'}
              onClick={() => setFilter('ALL')}
            >
              <span>{t('All')}</span>
              <em>{scan.findings.length}</em>
            </button>
            {activeSeverities.map((severity) => (
              <button
                key={severity}
                type="button"
                className="skill-diag-filter-chip"
                data-severity={severity}
                data-tone={severityTone(severity)}
                aria-pressed={activeFilter === severity}
                onClick={() => setFilter(severity)}
              >
                <span>{severityLabel(severity)}</span>
                <em>{counts[severity]}</em>
              </button>
            ))}
          </div>

          <ul className="skill-diag-list" aria-label={t('Security findings')}>
            {visibleFindings.map((finding, index) => (
              <FindingRow
                key={`${finding.ruleId}:${finding.file ?? ''}:${finding.line ?? ''}:${index}`}
                finding={finding}
              />
            ))}
          </ul>

          {scan.truncatedFindings > 0 && (
            <ExtensionNote>
              {t('{{count}} additional finding(s) omitted.', { count: scan.truncatedFindings })}
            </ExtensionNote>
          )}
        </>
      )}
    </ExtensionSection>
  );
}
