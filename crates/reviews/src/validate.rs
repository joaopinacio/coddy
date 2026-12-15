use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;

use crate::diff::DiffIndex;
use crate::domain::{Finding, Severity};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caps {
    pub max_findings: usize,
    pub max_file_chars: usize,
    pub max_title_chars: usize,
    pub max_explanation_chars: usize,
    pub max_evidence_chars: usize,
    pub max_suggestion_chars: usize,
    pub max_range_lines: u32,
}

impl Default for Caps {
    fn default() -> Self {
        Self {
            max_findings: 20,
            max_file_chars: 1024,
            max_title_chars: 200,
            max_explanation_chars: 4000,
            max_evidence_chars: 2000,
            max_suggestion_chars: 4000,
            max_range_lines: 100,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawFinding {
    pub file: String,
    pub line: i64,
    pub end_line: Option<i64>,
    pub severity: String,
    pub title: String,
    pub explanation: String,
    pub evidence: String,
    pub suggestion: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FinderOutput {
    pub summary: String,
    pub findings: Vec<RawFinding>,
    pub malformed: u32,
}

impl FinderOutput {
    pub fn cited_files(&self) -> BTreeSet<String> {
        self.findings
            .iter()
            .map(|finding| finding.file.clone())
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedPath {
    pub path: String,
    pub deleted: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Material {
    pub changed: Vec<ChangedPath>,
    pub diff: String,
    pub head_files: HashMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    OverCap,
    EmptyField,
    FieldTooLong,
    UnknownSeverity,
    BadLineRange,
    FileNotChanged,
    FileDeleted,
    OutsideDiff,
    FileUnreadable,
    EvidenceMismatch,
    Duplicate,
}

impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OverCap => "more findings than the cap",
            Self::EmptyField => "a required field is empty",
            Self::FieldTooLong => "a field is over its length cap",
            Self::UnknownSeverity => "unknown severity",
            Self::BadLineRange => "the line range is not valid",
            Self::FileNotChanged => "the file is not changed by the pull request",
            Self::FileDeleted => "the file is deleted by the pull request",
            Self::OutsideDiff => "the lines are outside the diff hunks",
            Self::FileUnreadable => "the file is not readable in the snapshot",
            Self::EvidenceMismatch => "the evidence is not in the cited lines",
            Self::Duplicate => "the finding repeats an earlier one",
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Validated {
    pub accepted: Vec<Finding>,
    pub rejected: Vec<(usize, Rejection)>,
    pub malformed: u32,
}

impl Validated {
    pub fn invalid_count(&self) -> u32 {
        u32::try_from(self.rejected.len())
            .unwrap_or(u32::MAX)
            .saturating_add(self.malformed)
    }
}

pub fn validate(output: &FinderOutput, material: &Material, caps: &Caps) -> Validated {
    let diff = DiffIndex::parse(&material.diff);
    let changed: HashMap<&str, bool> = material
        .changed
        .iter()
        .map(|file| (file.path.as_str(), file.deleted))
        .collect();
    let mut validated = Validated {
        malformed: output.malformed,
        ..Validated::default()
    };
    let mut seen = HashSet::new();
    for (index, raw) in output.findings.iter().enumerate() {
        if index >= caps.max_findings {
            validated.rejected.push((index, Rejection::OverCap));
            continue;
        }
        match check(raw, material, &changed, &diff, caps) {
            Ok(finding) => {
                let key = (
                    finding.file.clone(),
                    finding.line,
                    finding.end_line,
                    finding.title.clone(),
                );
                if seen.insert(key) {
                    validated.accepted.push(finding);
                } else {
                    validated.rejected.push((index, Rejection::Duplicate));
                }
            }
            Err(rejection) => validated.rejected.push((index, rejection)),
        }
    }
    validated
}

fn check(
    raw: &RawFinding,
    material: &Material,
    changed: &HashMap<&str, bool>,
    diff: &DiffIndex,
    caps: &Caps,
) -> Result<Finding, Rejection> {
    let severity = shape(raw, caps)?;
    let (first, last) = lines(raw, caps)?;
    match changed.get(raw.file.as_str()) {
        None => return Err(Rejection::FileNotChanged),
        Some(true) => return Err(Rejection::FileDeleted),
        Some(false) => {}
    }
    if !diff.covers(&raw.file, first, last) {
        return Err(Rejection::OutsideDiff);
    }
    let content = material
        .head_files
        .get(&raw.file)
        .ok_or(Rejection::FileUnreadable)?;
    if !quotes(content, first, last, &raw.evidence) {
        return Err(Rejection::EvidenceMismatch);
    }
    let suggestion = raw
        .suggestion
        .as_deref()
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned);
    Ok(Finding {
        file: raw.file.clone(),
        line: first,
        end_line: raw.end_line.map(|_| last),
        severity,
        title: raw.title.trim().to_owned(),
        explanation: raw.explanation.trim().to_owned(),
        evidence: raw.evidence.clone(),
        suggestion,
    })
}

fn shape(raw: &RawFinding, caps: &Caps) -> Result<Severity, Rejection> {
    let required = [&raw.file, &raw.title, &raw.explanation, &raw.evidence];
    if required.iter().any(|text| text.trim().is_empty()) {
        return Err(Rejection::EmptyField);
    }
    let too_long = |text: &str, cap: usize| text.chars().count() > cap;
    if too_long(&raw.file, caps.max_file_chars)
        || too_long(&raw.title, caps.max_title_chars)
        || too_long(&raw.explanation, caps.max_explanation_chars)
        || too_long(&raw.evidence, caps.max_evidence_chars)
        || raw
            .suggestion
            .as_deref()
            .is_some_and(|text| too_long(text, caps.max_suggestion_chars))
    {
        return Err(Rejection::FieldTooLong);
    }
    Severity::parse(&raw.severity).ok_or(Rejection::UnknownSeverity)
}

fn lines(raw: &RawFinding, caps: &Caps) -> Result<(u32, u32), Rejection> {
    let first = u32::try_from(raw.line)
        .ok()
        .filter(|line| *line >= 1)
        .ok_or(Rejection::BadLineRange)?;
    let last = match raw.end_line {
        None => first,
        Some(end) => u32::try_from(end)
            .ok()
            .filter(|end| *end >= first)
            .ok_or(Rejection::BadLineRange)?,
    };
    if last - first >= caps.max_range_lines {
        return Err(Rejection::BadLineRange);
    }
    Ok((first, last))
}

fn normalise(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn quotes(content: &str, first: u32, last: u32, evidence: &str) -> bool {
    let wanted = normalise(evidence);
    let skip = usize::try_from(first - 1).unwrap_or(usize::MAX);
    let count = usize::try_from(last - first + 1).unwrap_or(usize::MAX);
    let range: Vec<&str> = content.lines().skip(skip).take(count).collect();
    !wanted.is_empty() && range.len() == count && normalise(&range.join("\n")).contains(&wanted)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{
        Caps, ChangedPath, FinderOutput, Material, RawFinding, Rejection, Validated, validate,
    };
    use crate::domain::Severity;

    const LIB: &str = "fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\nfn danger(input: &str) {\n    let query = format!(\"SELECT * FROM t WHERE id = {input}\");\n    run(&query);\n}\n\nfn tail() {}\n";

    const DIFF: &str = "\
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,2 +1,3 @@
 fn add(a: i32, b: i32) -> i32 {
     a + b
+}
@@ -4,0 +5,4 @@
+fn danger(input: &str) {
+    let query = format!(\"SELECT * FROM t WHERE id = {input}\");
+    run(&query);
+}
diff --git a/gone.rs b/gone.rs
deleted file mode 100644
--- a/gone.rs
+++ /dev/null
@@ -1 +0,0 @@
-old
";

    fn material() -> Material {
        Material {
            changed: vec![
                ChangedPath {
                    path: "src/lib.rs".to_owned(),
                    deleted: false,
                },
                ChangedPath {
                    path: "gone.rs".to_owned(),
                    deleted: true,
                },
            ],
            diff: DIFF.to_owned(),
            head_files: HashMap::from([("src/lib.rs".to_owned(), LIB.to_owned())]),
        }
    }

    fn good() -> RawFinding {
        RawFinding {
            file: "src/lib.rs".to_owned(),
            line: 6,
            end_line: None,
            severity: "high".to_owned(),
            title: "SQL injection".to_owned(),
            explanation: "The input is placed in the query text.".to_owned(),
            evidence: "let query = format!(\"SELECT * FROM t WHERE id = {input}\");".to_owned(),
            suggestion: Some("Bind the value.".to_owned()),
        }
    }

    fn output(findings: Vec<RawFinding>) -> FinderOutput {
        FinderOutput {
            summary: "adds a query".to_owned(),
            findings,
            malformed: 0,
        }
    }

    fn run(findings: Vec<RawFinding>) -> Validated {
        validate(&output(findings), &material(), &Caps::default())
    }

    fn only_rejection(findings: Vec<RawFinding>) -> Rejection {
        let validated = run(findings);
        assert!(validated.accepted.is_empty(), "{:?}", validated.accepted);
        assert_eq!(validated.rejected.len(), 1);
        validated.rejected[0].1
    }

    #[test]
    fn a_finding_on_a_diff_line_with_matching_evidence_is_accepted() {
        let validated = run(vec![good()]);

        assert_eq!(validated.rejected, []);
        assert_eq!(validated.accepted.len(), 1);
        let finding = &validated.accepted[0];
        assert_eq!(finding.file, "src/lib.rs");
        assert_eq!(finding.line, 6);
        assert_eq!(finding.end_line, None);
        assert_eq!(finding.severity, Severity::High);
        assert_eq!(finding.evidence, good().evidence);
        assert_eq!(finding.suggestion.as_deref(), Some("Bind the value."));
    }

    #[test]
    fn a_line_outside_every_hunk_is_dropped() {
        let mut finding = good();
        finding.line = 10;
        finding.evidence = "fn tail() {}".to_owned();

        assert_eq!(only_rejection(vec![finding]), Rejection::OutsideDiff);
    }

    #[test]
    fn a_line_past_the_end_of_the_file_is_dropped() {
        let mut finding = good();
        finding.line = 400;

        assert_eq!(only_rejection(vec![finding]), Rejection::OutsideDiff);
    }

    #[test]
    fn evidence_that_is_not_in_the_cited_line_is_dropped() {
        let mut finding = good();
        finding.evidence = "let query = sqlx::query(\"SELECT 1\");".to_owned();

        assert_eq!(only_rejection(vec![finding]), Rejection::EvidenceMismatch);
    }

    #[test]
    fn evidence_from_a_neighbour_line_outside_the_range_is_dropped() {
        let mut finding = good();
        finding.evidence = "run(&query);".to_owned();

        assert_eq!(only_rejection(vec![finding]), Rejection::EvidenceMismatch);
    }

    #[test]
    fn evidence_matches_after_whitespace_normalisation() {
        let mut finding = good();
        finding.evidence =
            "  let   query =\n format!(\"SELECT * FROM t WHERE id = {input}\");  ".to_owned();

        assert_eq!(run(vec![finding]).accepted.len(), 1);
    }

    #[test]
    fn evidence_may_span_the_lines_of_the_range() {
        let mut finding = good();
        finding.line = 6;
        finding.end_line = Some(7);
        finding.evidence =
            "format!(\"SELECT * FROM t WHERE id = {input}\"); run(&query);".to_owned();

        let validated = run(vec![finding]);

        assert_eq!(validated.accepted.len(), 1);
        assert_eq!(validated.accepted[0].end_line, Some(7));
    }

    #[test]
    fn a_range_that_runs_past_the_end_of_the_file_content_is_dropped() {
        let mut material = material();
        material.head_files.insert(
            "src/lib.rs".to_owned(),
            LIB.lines().take(6).collect::<Vec<_>>().join("\n"),
        );
        let mut finding = good();
        finding.end_line = Some(8);

        let validated = validate(&output(vec![finding]), &material, &Caps::default());

        assert_eq!(validated.rejected, [(0, Rejection::EvidenceMismatch)]);
    }

    #[test]
    fn blank_evidence_never_matches() {
        let mut finding = good();
        finding.evidence = " \n\t ".to_owned();

        assert_eq!(only_rejection(vec![finding]), Rejection::EmptyField);
    }

    #[test]
    fn a_file_the_pull_request_does_not_change_is_dropped() {
        let mut finding = good();
        finding.file = "src/other.rs".to_owned();

        assert_eq!(only_rejection(vec![finding]), Rejection::FileNotChanged);
    }

    #[test]
    fn a_deleted_file_is_dropped() {
        let mut finding = good();
        finding.file = "gone.rs".to_owned();
        finding.line = 1;

        assert_eq!(only_rejection(vec![finding]), Rejection::FileDeleted);
    }

    #[test]
    fn paths_that_escape_the_snapshot_are_dropped_before_any_read() {
        for file in [
            "../../etc/passwd",
            "/etc/passwd",
            "src/../src/lib.rs",
            "./src/lib.rs",
            "src//lib.rs",
            "src/lib.rs/",
            "SRC/LIB.RS",
            "src\\lib.rs",
            "head/src/lib.rs",
        ] {
            let mut finding = good();
            finding.file = file.to_owned();

            assert_eq!(
                only_rejection(vec![finding]),
                Rejection::FileNotChanged,
                "{file}"
            );
        }
    }

    #[test]
    fn a_changed_file_with_no_content_in_the_snapshot_is_dropped() {
        let mut material = material();
        material.head_files.clear();

        let validated = validate(&output(vec![good()]), &material, &Caps::default());

        assert_eq!(validated.rejected, [(0, Rejection::FileUnreadable)]);
    }

    #[test]
    fn bad_line_numbers_are_dropped() {
        for (line, end_line) in [
            (0, None),
            (-3, None),
            (6, Some(5)),
            (6, Some(0)),
            (6, Some(-1)),
        ] {
            let mut finding = good();
            finding.line = line;
            finding.end_line = end_line;

            assert_eq!(
                only_rejection(vec![finding]),
                Rejection::BadLineRange,
                "{line} {end_line:?}"
            );
        }
        let mut huge = good();
        huge.line = i64::from(u32::MAX) + 1;
        assert_eq!(only_rejection(vec![huge]), Rejection::BadLineRange);
    }

    #[test]
    fn a_range_that_leaves_the_hunk_is_dropped() {
        let mut finding = good();
        finding.line = 6;
        finding.end_line = Some(9);

        assert_eq!(only_rejection(vec![finding]), Rejection::OutsideDiff);
    }

    #[test]
    fn an_over_long_range_is_dropped() {
        let caps = Caps {
            max_range_lines: 1,
            ..Caps::default()
        };
        let mut finding = good();
        finding.end_line = Some(7);

        let validated = validate(&output(vec![finding]), &material(), &caps);

        assert_eq!(validated.rejected, [(0, Rejection::BadLineRange)]);
    }

    #[test]
    fn unknown_severities_are_dropped() {
        for severity in ["", "HIGH", "blocker", "info"] {
            let mut finding = good();
            finding.severity = severity.to_owned();

            assert_eq!(
                only_rejection(vec![finding]),
                Rejection::UnknownSeverity,
                "{severity:?}"
            );
        }
    }

    #[test]
    fn empty_required_fields_are_dropped() {
        let blank = |edit: fn(&mut RawFinding)| {
            let mut finding = good();
            edit(&mut finding);
            finding
        };
        for finding in [
            blank(|f| f.file = String::new()),
            blank(|f| f.title = "  ".to_owned()),
            blank(|f| f.explanation = String::new()),
            blank(|f| f.evidence = String::new()),
        ] {
            assert_eq!(only_rejection(vec![finding]), Rejection::EmptyField);
        }
    }

    #[test]
    fn a_blank_suggestion_is_treated_as_none() {
        let mut finding = good();
        finding.suggestion = Some("  ".to_owned());

        assert_eq!(run(vec![finding]).accepted[0].suggestion, None);
    }

    #[test]
    fn over_long_fields_are_dropped_not_truncated() {
        let caps = Caps {
            max_title_chars: 5,
            ..Caps::default()
        };

        let validated = validate(&output(vec![good()]), &material(), &caps);

        assert_eq!(validated.rejected, [(0, Rejection::FieldTooLong)]);
        let caps = Caps {
            max_explanation_chars: 5,
            ..Caps::default()
        };
        assert_eq!(
            validate(&output(vec![good()]), &material(), &caps).rejected,
            [(0, Rejection::FieldTooLong)]
        );
        let caps = Caps {
            max_evidence_chars: 5,
            ..Caps::default()
        };
        assert_eq!(
            validate(&output(vec![good()]), &material(), &caps).rejected,
            [(0, Rejection::FieldTooLong)]
        );
        let caps = Caps {
            max_suggestion_chars: 3,
            ..Caps::default()
        };
        assert_eq!(
            validate(&output(vec![good()]), &material(), &caps).rejected,
            [(0, Rejection::FieldTooLong)]
        );
        let caps = Caps {
            max_file_chars: 3,
            ..Caps::default()
        };
        assert_eq!(
            validate(&output(vec![good()]), &material(), &caps).rejected,
            [(0, Rejection::FieldTooLong)]
        );
    }

    #[test]
    fn findings_over_the_cap_are_counted_and_not_accepted() {
        let caps = Caps {
            max_findings: 2,
            ..Caps::default()
        };
        let mut second = good();
        second.title = "second".to_owned();
        let mut third = good();
        third.title = "third".to_owned();

        let validated = validate(&output(vec![good(), second, third]), &material(), &caps);

        assert_eq!(validated.accepted.len(), 2);
        assert_eq!(validated.rejected, [(2, Rejection::OverCap)]);
        assert_eq!(validated.invalid_count(), 1);
    }

    #[test]
    fn a_repeated_finding_is_dropped() {
        let validated = run(vec![good(), good()]);

        assert_eq!(validated.accepted.len(), 1);
        assert_eq!(validated.rejected, [(1, Rejection::Duplicate)]);
    }

    #[test]
    fn valid_findings_survive_next_to_fabricated_ones_in_order() {
        let mut outside = good();
        outside.line = 10;
        let mut invented = good();
        invented.evidence = "this text is nowhere".to_owned();
        let mut second = good();
        second.title = "another".to_owned();
        second.line = 7;
        second.evidence = "run(&query);".to_owned();

        let validated = run(vec![outside, good(), invented, second]);

        let titles: Vec<_> = validated
            .accepted
            .iter()
            .map(|f| f.title.as_str())
            .collect();
        assert_eq!(titles, ["SQL injection", "another"]);
        assert_eq!(
            validated.rejected,
            [
                (0, Rejection::OutsideDiff),
                (2, Rejection::EvidenceMismatch)
            ]
        );
    }

    #[test]
    fn malformed_entries_count_as_invalid_findings() {
        let mut out = output(vec![good()]);
        out.malformed = 3;

        let validated = validate(&out, &material(), &Caps::default());

        assert_eq!(validated.accepted.len(), 1);
        assert_eq!(validated.invalid_count(), 3);
    }

    #[test]
    fn no_findings_is_an_empty_valid_result() {
        let validated = run(vec![]);

        assert_eq!(validated, Validated::default());
    }

    #[test]
    fn the_cited_files_are_collected_once() {
        let mut other = good();
        other.file = "src/other.rs".to_owned();

        let cited = output(vec![good(), good(), other]).cited_files();

        assert_eq!(
            cited.into_iter().collect::<Vec<_>>(),
            ["src/lib.rs", "src/other.rs"]
        );
    }
}
