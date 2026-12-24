//! Collision-free local citation label allocation per response or artifact version.
//! Manual sources use `A1`, `A2`, ...; auto search batch sources use `B1`, `B2`, ...;
//! attachment sources use `F1`, `F2`, ...

use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelGroup {
    Manual,
    AutoBatch,
    Attachment,
}

impl LabelGroup {
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Manual => "A",
            Self::AutoBatch => "B",
            Self::Attachment => "F",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::AutoBatch => "autoBatch",
            Self::Attachment => "attachment",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "manual" => Some(Self::Manual),
            "autoBatch" => Some(Self::AutoBatch),
            "attachment" => Some(Self::Attachment),
            _ => None,
        }
    }
}

/// Allocates monotonically increasing, collision-free labels across rounds.
#[derive(Debug, Default)]
pub struct LabelAllocator {
    used: HashSet<String>,
    next_manual: usize,
    next_auto: usize,
    next_attachment: usize,
}

impl LabelAllocator {
    pub fn new() -> Self {
        Self {
            used: HashSet::new(),
            next_manual: 1,
            next_auto: 1,
            next_attachment: 1,
        }
    }

    pub fn from_existing<'a>(labels: impl IntoIterator<Item = &'a str>) -> Self {
        let mut alloc = Self::new();
        for label in labels {
            alloc.reserve(label);
        }
        alloc
    }

    pub fn reserve(&mut self, label: &str) {
        let trimmed = label.trim().to_ascii_uppercase();
        if trimmed.is_empty() {
            return;
        }
        self.used.insert(trimmed.clone());
        if let Some((group, num)) = parse_label_parts(&trimmed) {
            match group {
                LabelGroup::Manual => self.next_manual = self.next_manual.max(num + 1),
                LabelGroup::AutoBatch => self.next_auto = self.next_auto.max(num + 1),
                LabelGroup::Attachment => self.next_attachment = self.next_attachment.max(num + 1),
            }
        }
    }

    pub fn next(&mut self, group: LabelGroup) -> String {
        let counter = match group {
            LabelGroup::Manual => &mut self.next_manual,
            LabelGroup::AutoBatch => &mut self.next_auto,
            LabelGroup::Attachment => &mut self.next_attachment,
        };
        loop {
            let candidate = format!("{}{}", group.prefix(), *counter);
            *counter += 1;
            if self.used.insert(candidate.clone()) {
                return candidate;
            }
        }
    }
}

pub fn parse_label_parts(label: &str) -> Option<(LabelGroup, usize)> {
    let mut chars = label.chars();
    let prefix = chars.next()?;
    let group = match prefix {
        'A' => LabelGroup::Manual,
        'B' => LabelGroup::AutoBatch,
        'F' => LabelGroup::Attachment,
        _ => return None,
    };
    let rest: String = chars.collect();
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let num = rest.parse::<usize>().ok()?;
    if num == 0 {
        return None;
    }
    Some((group, num))
}

pub fn is_valid_local_label(label: &str) -> bool {
    parse_label_parts(label).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocates_non_colliding_labels_across_groups_and_rounds() {
        let mut alloc = LabelAllocator::new();
        assert_eq!(alloc.next(LabelGroup::Manual), "A1");
        assert_eq!(alloc.next(LabelGroup::AutoBatch), "B1");
        assert_eq!(alloc.next(LabelGroup::Attachment), "F1");
        assert_eq!(alloc.next(LabelGroup::AutoBatch), "B2");

        // Resuming from persisted labels continues without reusing rank-1 labels.
        let mut resumed = LabelAllocator::from_existing(["A1", "B1", "B2", "F1"]);
        assert_eq!(resumed.next(LabelGroup::AutoBatch), "B3");
        assert_eq!(resumed.next(LabelGroup::Manual), "A2");
        assert_eq!(resumed.next(LabelGroup::Attachment), "F2");
    }

    #[test]
    fn validates_label_grammar_strictly() {
        assert!(is_valid_local_label("A1"));
        assert!(is_valid_local_label("B12"));
        assert!(is_valid_local_label("F3"));
        assert!(!is_valid_local_label("A0"));
        assert!(!is_valid_local_label("1"));
        assert!(!is_valid_local_label("S1"));
        assert!(!is_valid_local_label("B1x"));
    }
}

#[cfg(test)]
mod coverage_gaps {
    use super::*;

    #[test]
    fn label_groups_and_reserved_labels_cover_all_variants() {
        assert_eq!(LabelGroup::Manual.prefix(), "A");
        assert_eq!(LabelGroup::AutoBatch.prefix(), "B");
        assert_eq!(LabelGroup::Attachment.prefix(), "F");
        assert_eq!(LabelGroup::Manual.as_str(), "manual");
        assert_eq!(LabelGroup::AutoBatch.as_str(), "autoBatch");
        assert_eq!(LabelGroup::Attachment.as_str(), "attachment");
        assert_eq!(LabelGroup::parse("manual"), Some(LabelGroup::Manual));
        assert_eq!(LabelGroup::parse("autoBatch"), Some(LabelGroup::AutoBatch));
        assert_eq!(LabelGroup::parse("attachment"), Some(LabelGroup::Attachment));
        assert_eq!(LabelGroup::parse("other"), None);

        let mut alloc = LabelAllocator::new();
        alloc.reserve("   ");
        alloc.reserve(" x1 ");
        alloc.reserve("a2");
        alloc.reserve("B5");
        alloc.reserve("F3");
        assert_eq!(alloc.next(LabelGroup::Manual), "A3");
        assert_eq!(alloc.next(LabelGroup::AutoBatch), "B6");
        assert_eq!(alloc.next(LabelGroup::Attachment), "F4");
        assert_eq!(parse_label_parts(""), None);
        assert_eq!(parse_label_parts("Z1"), None);
        assert_eq!(parse_label_parts("A"), None);
        assert_eq!(parse_label_parts("A1x"), None);
        assert_eq!(parse_label_parts("A999999999999999999999999999999"), None);
    }
}
