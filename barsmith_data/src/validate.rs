use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ValidationStatus {
    Pass,
    Warn,
    Fail,
}

impl ValidationStatus {
    pub fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Fail, _) | (_, Self::Fail) => Self::Fail,
            (Self::Warn, _) | (_, Self::Warn) => Self::Warn,
            _ => Self::Pass,
        }
    }

    pub fn is_pass(self) -> bool {
        self == Self::Pass
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FindingSeverity {
    Info,
    Warning,
    Error,
}

impl FindingSeverity {
    pub fn status(self) -> ValidationStatus {
        match self {
            Self::Info => ValidationStatus::Pass,
            Self::Warning => ValidationStatus::Warn,
            Self::Error => ValidationStatus::Fail,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationFinding {
    pub severity: FindingSeverity,
    pub code: String,
    pub message: String,
    pub timestamp: Option<DateTime<Utc>>,
    pub details: Option<String>,
}

impl ValidationFinding {
    pub fn info(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: FindingSeverity::Info,
            code: code.into(),
            message: message.into(),
            timestamp: None,
            details: None,
        }
    }

    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: FindingSeverity::Error,
            code: code.into(),
            message: message.into(),
            timestamp: None,
            details: None,
        }
    }

    pub fn warning(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: FindingSeverity::Warning,
            code: code.into(),
            message: message.into(),
            timestamp: None,
            details: None,
        }
    }

    pub fn at(mut self, timestamp: DateTime<Utc>) -> Self {
        self.timestamp = Some(timestamp);
        self
    }

    pub fn details(mut self, details: impl Into<String>) -> Self {
        self.details = Some(details.into());
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationReport {
    pub schema_version: u32,
    pub command: String,
    pub status: ValidationStatus,
    pub summary: String,
    pub findings: Vec<ValidationFinding>,
}

impl ValidationReport {
    pub fn new(command: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            schema_version: 1,
            command: command.into(),
            status: ValidationStatus::Pass,
            summary: summary.into(),
            findings: Vec::new(),
        }
    }

    pub fn push(&mut self, finding: ValidationFinding) {
        self.status = self.status.merge(finding.severity.status());
        self.findings.push(finding);
    }

    pub fn fail_if(&mut self, condition: bool, code: &str, message: impl Into<String>) {
        if condition {
            self.push(ValidationFinding::error(code, message));
        }
    }

    pub fn warn_if(&mut self, condition: bool, code: &str, message: impl Into<String>) {
        if condition {
            self.push(ValidationFinding::warning(code, message));
        }
    }
}
