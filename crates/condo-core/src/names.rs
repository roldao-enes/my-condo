//! Names in the bank statement that identify who a movement is with: a provider (an expense) or
//! an owner's account (income). Normalization and matching. Ported from
//! `app/finances/domain/tags.ts`.

use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchType {
    Exact,
    Contains,
}

impl MatchType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Contains => "contains",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "exact" => Some(Self::Exact),
            "contains" => Some(Self::Contains),
            _ => None,
        }
    }
}

/// What a statement name stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkTarget {
    /// A provider: matches expenses (negative movements).
    Provider(i64),
    /// An owner's account: matches income (positive movements).
    Owner { owner_id: i64, unit_id: i64 },
}

impl LinkTarget {
    fn matches_amount(self, amount: i64) -> bool {
        match self {
            Self::Provider(_) => amount < 0,
            Self::Owner { .. } => amount > 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkName {
    pub id: i64,
    /// Already normalized (see [`normalize_name`]).
    pub pattern: String,
    pub match_type: MatchType,
    pub target: LinkTarget,
}

/// Uppercases, strips diacritics and collapses every non-alphanumeric run into one space.
pub fn normalize_name(value: &str) -> String {
    let upper: String = value
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_uppercase)
        .collect();
    upper
        .split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Picks the single most specific name for a bank movement, or `None` when there is no
/// match or the match is ambiguous.
pub fn match_name<'a>(
    description: &str,
    amount: i64,
    names: &'a [LinkName],
) -> Option<&'a LinkName> {
    let name = normalize_name(description);
    let padded = format!(" {name} ");
    let mut matches: Vec<&LinkName> = names
        .iter()
        .filter(|candidate| {
            candidate.target.matches_amount(amount)
                && match candidate.match_type {
                    MatchType::Exact => name == candidate.pattern,
                    MatchType::Contains => padded.contains(&format!(" {} ", candidate.pattern)),
                }
        })
        .collect();
    // Exact before contains, then longer pattern first. Stable, like the JS sort.
    matches.sort_by(|a, b| {
        let exact = |t: &LinkName| t.match_type == MatchType::Exact;
        exact(b)
            .cmp(&exact(a))
            .then(b.pattern.chars().count().cmp(&a.pattern.chars().count()))
    });

    let first = *matches.first()?;
    if let Some(second) = matches.get(1) {
        if first.match_type == second.match_type
            && first.pattern.chars().count() == second.pattern.chars().count()
        {
            return None;
        }
    }
    if first.match_type == MatchType::Contains {
        let first_padded = format!(" {} ", first.pattern);
        if matches
            .iter()
            .any(|tag| !first_padded.contains(&format!(" {} ", tag.pattern)))
        {
            return None;
        }
    }
    Some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name() -> LinkName {
        LinkName {
            id: 1,
            pattern: "MARINA SEQUEIRA".into(),
            match_type: MatchType::Contains,
            target: LinkTarget::Provider(1),
        }
    }

    #[test]
    fn matches_normalized_names_with_accents_punctuation_and_changing_references() {
        assert_eq!(
            normalize_name("  TRF.P/ Mária   Silva "),
            "TRF P MARIA SILVA"
        );
        let names = [name()];
        assert_eq!(
            match_name("TRF.P/ Marina Sequeira REF 123", -7500, &names).map(|t| t.id),
            Some(1)
        );
        assert!(match_name("TRF.P/ Marina Sequeiraa", -7500, &names).is_none());
        assert!(match_name("TRF.P/ Marina Sequeira", 7500, &names).is_none());
    }

    #[test]
    fn prefers_exact_then_specific_names_and_leaves_ambiguous_names_unclassified() {
        let exact = LinkName {
            id: 2,
            pattern: "TRF P MARINA SEQUEIRA".into(),
            match_type: MatchType::Exact,
            ..name()
        };
        assert_eq!(
            match_name("TRF.P/ Marina Sequeira", -7500, &[name(), exact]).map(|t| t.id),
            Some(2)
        );

        let shorter = LinkName {
            id: 3,
            pattern: "MARINA".into(),
            ..name()
        };
        assert_eq!(
            match_name("Marina Sequeira", -7500, &[shorter, name()]).map(|t| t.id),
            Some(1)
        );

        let other = LinkName {
            id: 4,
            pattern: "MARIA OLIVEIRA".into(),
            ..name()
        };
        assert!(match_name("Marina Sequeira Maria Oliveira", -7500, &[name(), other]).is_none());

        let payer = LinkName {
            target: LinkTarget::Owner {
                owner_id: 1,
                unit_id: 1,
            },
            ..name()
        };
        assert_eq!(
            match_name("Marina Sequeira", 10_000, std::slice::from_ref(&payer)).map(|t| t.target),
            Some(payer.target)
        );
        // An owner's name never matches an expense.
        assert!(match_name("Marina Sequeira", -10_000, &[payer]).is_none());
    }

    #[test]
    fn normalizes_unicode_edge_cases() {
        assert_eq!(normalize_name("ção / ÀÉÎ"), "CAO AEI");
        assert_eq!(normalize_name("---"), "");
        assert_eq!(normalize_name("a1  b2"), "A1 B2");
    }
}
