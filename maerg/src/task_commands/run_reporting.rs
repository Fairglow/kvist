use super::{Task, TaskContext, VerificationResult};

pub(super) fn phase(context: &TaskContext, task: &Task, state: &str, detail: &str) {
    blad::diagnostic!(
        "\nTask `{}` in `{}` ({}): {state}. {detail}",
        task.public_id(),
        context.component_path.display(),
        task.phase_label(),
    );
}

pub(super) fn reason(reason: Option<&str>) -> String {
    reason
        .and_then(|text| text.lines().next())
        .filter(|line| !line.trim().is_empty())
        .map_or_else(String::new, |line| format!(" {}", excerpt(line)))
}

pub(super) fn contract_failure(result: &VerificationResult) -> String {
    let mut summary = "Authoring finished; public contract tests failed.".to_owned();
    let failed_case = result.stdout.lines().find_map(|line| {
        line.strip_prefix("test ")
            .and_then(|line| line.strip_suffix(" ... FAILED"))
    });
    if let Some(case) = failed_case {
        summary.push_str(&format!(" Failing test: {}.", excerpt(case)));
        // Libtest follows this test's panic location with the assertion diagnostic.
        let panic = format!("thread '{case}'");
        if let Some(assertion) = result
            .stdout
            .lines()
            .skip_while(|line| !line.starts_with(&panic) || !line.contains(" panicked at "))
            .nth(1)
            .filter(|line| !line.trim().is_empty())
        {
            summary.push_str(&format!(" {}", excerpt(assertion)));
        }
    }
    summary
}

fn excerpt(line: &str) -> String {
    crate::bark::truncate(&crate::presentation::sanitize(line.trim()), 180)
}
