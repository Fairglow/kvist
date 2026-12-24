//! Role-parameterized execution: the four core Kvist roles and the
//! defaults that apply when a caller does not state them.
//!
//! A role selects a profile through the registry
//! ([`crate::registry::Registry::resolve_role`]); this module only
//! resolves the execution parameters for a selected native model.
//! It grants no authority: the embedding host still injects prompts,
//! tool brokers, and budget ceilings.

use crate::ReasoningEffort;
use crate::registry::NativeModel;

/// The four core Kvist roles.
///
/// ```rust
/// use sav::runtime::Role;
///
/// assert_eq!(Role::Navigator.as_str(), "navigator");
/// assert_eq!(Role::parse("security-reviewer"), Some(Role::SecurityReviewer));
/// assert_eq!(Role::parse("bogus"), None);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// Front-end guide and task exploration context.
    Navigator,
    /// Implementation, code editing, and test execution context.
    Developer,
    /// System modeling, architectural review, and proposal drafting.
    Architect,
    /// Vulnerability analysis, compliance inspection, and security audit.
    SecurityReviewer,
}

impl Role {
    /// The stable registry name for this role.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Navigator => "navigator",
            Self::Developer => "developer",
            Self::Architect => "architect",
            Self::SecurityReviewer => "security-reviewer",
        }
    }

    /// Parse a registry role name.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "navigator" => Some(Self::Navigator),
            "developer" => Some(Self::Developer),
            "architect" => Some(Self::Architect),
            "security-reviewer" => Some(Self::SecurityReviewer),
            _ => None,
        }
    }

    /// Whether this role has an implicit execution default when the
    /// caller states neither effort nor reserve. Only the navigator
    /// does: it is a low-latency guidance role.
    pub const fn has_implicit_defaults(self) -> bool {
        matches!(self, Self::Navigator)
    }
}

/// The execution parameters resolved for one role and native model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleExecution {
    /// The model the role's profile selects.
    pub model: String,
    /// The reasoning effort to run with.
    pub reasoning_effort: ReasoningEffort,
    /// The response reserve to budget for this run.
    pub response_reserve: u32,
}

/// The navigator's implicit reasoning effort when the caller omits it.
pub const NAVIGATOR_DEFAULT_EFFORT: ReasoningEffort = ReasoningEffort::Low;
/// The navigator's implicit response reserve when the caller omits it.
pub const NAVIGATOR_DEFAULT_RESPONSE_RESERVE: u32 = 512;

/// Resolve the execution parameters for `role` on `native`.
///
/// The model always comes from the native profile. The caller-provided
/// `effort` and `response_reserve` are kept verbatim for every role
/// except the navigator: when the caller omits them, the navigator
/// falls back to [`NAVIGATOR_DEFAULT_EFFORT`] and
/// [`NAVIGATOR_DEFAULT_RESPONSE_RESERVE`]. Other roles require the
/// caller to state both values, so a missing budget is an explicit
/// error rather than a silent guess.
///
/// ```rust
/// use sav::{LocalModelProvider, ReasoningEffort, registry::NativeModel};
/// use sav::runtime::Role;
///
/// let native = NativeModel::new(
///     LocalModelProvider::LlamaServer,
///     "http://127.0.0.1:8080".to_owned(),
///     "nav-model".to_owned(),
/// );
/// let execution = sav::resolve_role_execution(Role::Navigator, &native, None, 0).unwrap();
/// assert_eq!(execution.model, "nav-model");
/// assert_eq!(execution.reasoning_effort, ReasoningEffort::Low);
/// assert_eq!(execution.response_reserve, 512);
/// ```
pub fn resolve_role_execution(
    role: Role,
    native: &NativeModel,
    effort: Option<ReasoningEffort>,
    response_reserve: u32,
) -> Result<RoleExecution, String> {
    let reasoning_effort = match effort {
        Some(effort) => effort,
        None if role.has_implicit_defaults() => NAVIGATOR_DEFAULT_EFFORT,
        None => {
            return Err(format!(
                "role `{}` requires an explicit reasoning effort",
                role.as_str()
            ));
        }
    };
    let response_reserve = if response_reserve == 0 && role.has_implicit_defaults() {
        NAVIGATOR_DEFAULT_RESPONSE_RESERVE
    } else if response_reserve == 0 {
        return Err(format!(
            "role `{}` requires an explicit response reserve",
            role.as_str()
        ));
    } else {
        response_reserve
    };
    Ok(RoleExecution {
        model: native.model.clone(),
        reasoning_effort,
        response_reserve,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LocalModelProvider;

    fn native(model: &str) -> NativeModel {
        NativeModel::new(
            LocalModelProvider::LlamaServer,
            "http://127.0.0.1:8080".to_owned(),
            model.to_owned(),
        )
    }

    #[test]
    fn navigator_defaults_apply_only_when_omitted() {
        let execution = resolve_role_execution(Role::Navigator, &native("nav"), None, 0).unwrap();
        assert_eq!(execution.model, "nav");
        assert_eq!(execution.reasoning_effort, ReasoningEffort::Low);
        assert_eq!(execution.response_reserve, 512);

        // Caller-provided navigator values are kept verbatim.
        let execution = resolve_role_execution(
            Role::Navigator,
            &native("nav"),
            Some(ReasoningEffort::High),
            2048,
        )
        .unwrap();
        assert_eq!(execution.reasoning_effort, ReasoningEffort::High);
        assert_eq!(execution.response_reserve, 2048);
    }

    #[test]
    fn other_roles_keep_caller_settings_and_require_them() {
        let execution = resolve_role_execution(
            Role::Developer,
            &native("dev"),
            Some(ReasoningEffort::Medium),
            1024,
        )
        .unwrap();
        assert_eq!(execution.model, "dev");
        assert_eq!(execution.reasoning_effort, ReasoningEffort::Medium);
        assert_eq!(execution.response_reserve, 1024);

        assert!(resolve_role_execution(Role::Developer, &native("dev"), None, 1024).is_err());
        assert!(
            resolve_role_execution(
                Role::Developer,
                &native("dev"),
                Some(ReasoningEffort::Medium),
                0
            )
            .is_err()
        );
    }

    #[test]
    fn role_names_round_trip() {
        for role in [
            Role::Navigator,
            Role::Developer,
            Role::Architect,
            Role::SecurityReviewer,
        ] {
            assert_eq!(Role::parse(role.as_str()), Some(role));
        }
        assert_eq!(Role::parse(""), None);
    }
}
