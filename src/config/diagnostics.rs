//! Redacted and bounded diagnostics for an admitted startup snapshot.

use std::fmt;

use super::compatibility::ACCEPTED_NOT_EMULATED;
use super::startup::StartupConfig;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Diagnostic {
    NotEmulated(&'static str),
    RejectAfterNotEnforced,
    RejectAfterInvalid,
    RejectAfterBelowReferenceWarning,
    RtSpinConflict,
    AdaptiveSpinUnresolved,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotEmulated(field) => write!(f, "{field}: recognized but not applied"),
            Self::RejectAfterNotEnforced => f.write_str("AWG_REJECT_AFTER: not enforced locally"),
            Self::RejectAfterInvalid => f.write_str("AWG_REJECT_AFTER: invalid range"),
            Self::RejectAfterBelowReferenceWarning => {
                f.write_str("AWG_REJECT_AFTER: lower bound below reference warning threshold")
            }
            Self::RtSpinConflict => f.write_str("AWG_RT/AWG_SPIN: requested settings conflict"),
            Self::AdaptiveSpinUnresolved => f.write_str("AWG_SPIN: adaptive limits unresolved"),
        }
    }
}

/// Emits only field identifiers and static messages, never supplied values.
pub fn collect(config: &StartupConfig<'_>) -> Vec<Diagnostic> {
    let compatibility = config.compatibility();
    let mut warnings = Vec::with_capacity(9);
    for (field, present) in ACCEPTED_NOT_EMULATED
        .into_iter()
        .zip(compatibility.not_emulated)
    {
        if present {
            warnings.push(Diagnostic::NotEmulated(field));
        }
    }
    if compatibility.reject_after_present {
        warnings.push(Diagnostic::RejectAfterNotEnforced);
    }
    if compatibility.reject_after_invalid {
        warnings.push(Diagnostic::RejectAfterInvalid);
    }
    if compatibility.reject_after_below_reference_warning {
        warnings.push(Diagnostic::RejectAfterBelowReferenceWarning);
    }
    let summary = config.summary();
    if summary.requested_rt_spin_conflict {
        warnings.push(Diagnostic::RtSpinConflict);
    }
    if summary.adaptive_spin_requested {
        warnings.push(Diagnostic::AdaptiveSpinUnresolved);
    }
    warnings
}
