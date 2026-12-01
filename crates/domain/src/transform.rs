//! Stream transform selection for a source (server specification 5.24):
//! manual choice > rule by scope and priority > rule with automatic detection.

use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleScope {
    Global,
    Root(Uuid),
    /// HTTP source domain (without port, lowercase). Also applies to subdomains.
    HttpDomain(String),
}

#[derive(Debug, Clone)]
pub struct Rule {
    pub id: Uuid,
    pub transform_id: String,
    pub scope: RuleScope,
    pub auto_detect: bool,
    pub priority: i32,
    pub enabled: bool,
}

/// Where the source lives.
#[derive(Debug, Clone)]
pub enum SourceLocation<'a> {
    Root(Uuid),
    HttpHost(&'a str),
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    None,
    Manual { transform_id: String },
    Rule { rule_id: Uuid, transform_id: String },
}

fn domain_matches(rule_domain: &str, host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let rule = rule_domain
        .trim()
        .trim_start_matches("*.")
        .to_ascii_lowercase();
    host == rule || host.ends_with(&format!(".{rule}"))
}

fn applies(rule: &Rule, location: &SourceLocation<'_>) -> bool {
    match (&rule.scope, location) {
        (RuleScope::Global, _) => true,
        (RuleScope::Root(id), SourceLocation::Root(root)) => id == root,
        (RuleScope::HttpDomain(domain), SourceLocation::HttpHost(host)) => {
            domain_matches(domain, host)
        }
        _ => false,
    }
}

/// A more specific scope wins over a global one at the same priority.
fn specificity(scope: &RuleScope) -> u8 {
    match scope {
        RuleScope::Global => 0,
        RuleScope::Root(_) | RuleScope::HttpDomain(_) => 1,
    }
}

/// Selects a transform. `detects(transform_id)` says whether the implementation recognizes the source
/// by its first bytes (called only for rules with `auto_detect`).
pub fn choose(
    manual: Option<&str>,
    rules: &[Rule],
    location: &SourceLocation<'_>,
    mut detects: impl FnMut(&str) -> bool,
) -> Choice {
    if let Some(id) = manual {
        return Choice::Manual {
            transform_id: id.to_owned(),
        };
    }
    let mut candidates: Vec<&Rule> = rules
        .iter()
        .filter(|r| r.enabled && applies(r, location))
        .collect();
    candidates.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then(specificity(&b.scope).cmp(&specificity(&a.scope)))
    });
    // Rules without detection take precedence; a rule with detection is used only when the source is recognized.
    let (plain, detecting): (Vec<&Rule>, Vec<&Rule>) =
        candidates.into_iter().partition(|r| !r.auto_detect);
    if let Some(rule) = plain.first() {
        return Choice::Rule {
            rule_id: rule.id,
            transform_id: rule.transform_id.clone(),
        };
    }
    detecting
        .into_iter()
        .find(|r| detects(&r.transform_id))
        .map_or(Choice::None, |r| Choice::Rule {
            rule_id: r.id,
            transform_id: r.transform_id.clone(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(transform: &str, scope: RuleScope, priority: i32, auto_detect: bool) -> Rule {
        Rule {
            id: Uuid::now_v7(),
            transform_id: transform.into(),
            scope,
            auto_detect,
            priority,
            enabled: true,
        }
    }

    #[test]
    fn manual_choice_wins() {
        let rules = [rule("a", RuleScope::Global, 100, false)];
        let c = choose(Some("m"), &rules, &SourceLocation::Other, |_| true);
        assert_eq!(
            c,
            Choice::Manual {
                transform_id: "m".into()
            }
        );
    }

    #[test]
    fn rules_by_scope_and_priority() {
        let root = Uuid::now_v7();
        let rules = [
            rule("global", RuleScope::Global, 0, false),
            rule("root", RuleScope::Root(root), 0, false),
            rule("other-root", RuleScope::Root(Uuid::now_v7()), 50, false),
            rule("cdn", RuleScope::HttpDomain("example.com".into()), 0, false),
        ];
        let pick = |loc: SourceLocation<'_>| match choose(None, &rules, &loc, |_| false) {
            Choice::Rule { transform_id, .. } => transform_id,
            other => panic!("{other:?}"),
        };
        assert_eq!(pick(SourceLocation::Root(root)), "root");
        assert_eq!(pick(SourceLocation::Root(Uuid::now_v7())), "global");
        assert_eq!(pick(SourceLocation::HttpHost("cdn.EXAMPLE.com")), "cdn");
        assert_eq!(
            pick(SourceLocation::HttpHost("example.com.evil.cz")),
            "global"
        );
    }

    #[test]
    fn higher_priority_beats_specific_scope() {
        let root = Uuid::now_v7();
        let rules = [
            rule("global", RuleScope::Global, 10, false),
            rule("root", RuleScope::Root(root), 0, false),
        ];
        let c = choose(None, &rules, &SourceLocation::Root(root), |_| false);
        assert!(matches!(c, Choice::Rule { transform_id, .. } if transform_id == "global"));
    }

    #[test]
    fn auto_detect_rules_apply_only_when_detected() {
        let rules = [rule("xor", RuleScope::Global, 0, true)];
        assert_eq!(
            choose(None, &rules, &SourceLocation::Other, |_| false),
            Choice::None
        );
        assert!(matches!(
            choose(None, &rules, &SourceLocation::Other, |id| id == "xor"),
            Choice::Rule { .. }
        ));
    }

    #[test]
    fn disabled_rules_are_ignored() {
        let mut r = rule("x", RuleScope::Global, 0, false);
        r.enabled = false;
        assert_eq!(
            choose(None, &[r], &SourceLocation::Other, |_| true),
            Choice::None
        );
    }
}
