use crate::validate::{FindingSeverity, ValidationReport, ValidationStatus};

pub fn summary_markdown(title: &str, report: &ValidationReport, extra_lines: &[String]) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {title}\n\n"));
    out.push_str(&format!("Status: `{}`\n\n", status_label(report.status)));
    out.push_str(&format!("{}\n\n", report.summary));
    for line in extra_lines {
        out.push_str("- ");
        out.push_str(line);
        out.push('\n');
    }
    if !extra_lines.is_empty() {
        out.push('\n');
    }
    out.push_str("## Findings\n\n");
    if report.findings.is_empty() {
        out.push_str("No findings.\n");
    } else {
        for finding in &report.findings {
            let severity = match finding.severity {
                FindingSeverity::Info => "info",
                FindingSeverity::Warning => "warning",
                FindingSeverity::Error => "error",
            };
            out.push_str(&format!(
                "- `{severity}` `{}`: {}",
                finding.code, finding.message
            ));
            if let Some(timestamp) = finding.timestamp {
                out.push_str(&format!(" at `{timestamp}`"));
            }
            if let Some(details) = &finding.details {
                out.push_str(&format!(" ({details})"));
            }
            out.push('\n');
        }
    }
    out
}

fn status_label(status: ValidationStatus) -> &'static str {
    match status {
        ValidationStatus::Pass => "pass",
        ValidationStatus::Warn => "warn",
        ValidationStatus::Fail => "fail",
    }
}
