//! Static navigation tree for the in-game Journal (Guidebook) panel.
//!
//! This is hand-authored, compile-time data — there is no server-driven or
//! user-editable catalog. Content itself lives in external `.md` files under
//! `client/assets/journal/` (see [`crate::journal::content::load`]), so
//! editing copy does not require a rebuild; only adding/removing/reordering
//! nav entries does.

/// One leaf entry inside a category's subcategory list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JournalSubcategory {
    /// Display label shown in the middle nav column.
    pub label: &'static str,
    /// Path to the markdown content file, relative to
    /// `client/assets/journal/`.
    pub content_file: &'static str,
}

/// One top-level entry in the left nav column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JournalCategory {
    /// Display label shown in the left nav column.
    pub label: &'static str,
    /// Markdown content file to show when this category has no
    /// subcategories (or before one is selected). `None` when the category
    /// only ever shows subcategory content.
    pub content_file: Option<&'static str>,
    /// Nested subcategories shown in the middle nav column when this
    /// category is selected. Empty when the category has none.
    pub subcategories: &'static [JournalSubcategory],
}

/// The full Journal navigation tree, in display order.
pub static JOURNAL_CATALOG: &[JournalCategory] = &[
    JournalCategory {
        label: "Quest Log",
        content_file: Some("quest_log.md"),
        subcategories: &[],
    },
    JournalCategory {
        label: "First Kill",
        content_file: Some("first_kill.md"),
        subcategories: &[],
    },
    JournalCategory {
        label: "Golden Shrines",
        content_file: Some("golden_shrines.md"),
        subcategories: &[],
    },
    JournalCategory {
        label: "Labyrinth",
        content_file: None,
        subcategories: &[
            JournalSubcategory {
                label: "Overview",
                content_file: "labyrinth/overview.md",
            },
            JournalSubcategory {
                label: "Lab I: Grolms",
                content_file: "labyrinth/lab_one_grolms.md",
            },
            JournalSubcategory {
                label: "Lab II: Lizards",
                content_file: "labyrinth/lab_two_lizards.md",
            },
            JournalSubcategory {
                label: "Lab III: Wizards",
                content_file: "labyrinth/lab_three_wizards.md",
            },
            JournalSubcategory {
                label: "Lab IV: Cultist Temple",
                content_file: "labyrinth/lab_four_cultist_temple.md",
            },
            JournalSubcategory {
                label: "Lab V: Graveyard",
                content_file: "labyrinth/lab_five_graveyard.md",
            },
            JournalSubcategory {
                label: "Lab VI: Light & Dark",
                content_file: "labyrinth/lab_six_light_and_dark.md",
            },
            JournalSubcategory {
                label: "Lab VII: Underwater",
                content_file: "labyrinth/lab_seven_underwater.md",
            },
            JournalSubcategory {
                label: "Lab VIII: Gold & Greed",
                content_file: "labyrinth/lab_eight_gold.md",
            },
            JournalSubcategory {
                label: "Lab IX: The Library",
                content_file: "labyrinth/lab_nine_library.md",
            },
            JournalSubcategory {
                label: "The Gatekeeper",
                content_file: "labyrinth/gatekeeper.md",
            },
        ],
    },
    JournalCategory {
        label: "Tower",
        content_file: Some("tower.md"),
        subcategories: &[],
    },
    JournalCategory {
        label: "Titles",
        content_file: Some("titles.md"),
        subcategories: &[],
    },
    JournalCategory {
        label: "Character Info",
        content_file: Some("character_info.md"),
        subcategories: &[],
    },
    JournalCategory {
        label: "Pentagram Quest",
        content_file: Some("pentagram_quest.md"),
        subcategories: &[],
    },
    JournalCategory {
        label: "Armor",
        content_file: Some("armor.md"),
        subcategories: &[],
    },
    JournalCategory {
        label: "Weapons",
        content_file: Some("weapons.md"),
        subcategories: &[],
    },
    JournalCategory {
        label: "Rings",
        content_file: Some("rings.md"),
        subcategories: &[],
    },
    JournalCategory {
        label: "Talents",
        content_file: Some("talents.md"),
        subcategories: &[],
    },
    JournalCategory {
        label: "Ability Stats",
        content_file: Some("ability_stats.md"),
        subcategories: &[],
    },
    JournalCategory {
        label: "Classes",
        content_file: Some("classes.md"),
        subcategories: &[],
    },
    JournalCategory {
        label: "Controls",
        content_file: Some("controls.md"),
        subcategories: &[],
    },
    JournalCategory {
        label: "Commands",
        content_file: Some("commands.md"),
        subcategories: &[],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_non_empty() {
        assert!(!JOURNAL_CATALOG.is_empty());
    }

    #[test]
    fn every_category_has_content_file_or_subcategories() {
        for cat in JOURNAL_CATALOG {
            assert!(
                cat.content_file.is_some() || !cat.subcategories.is_empty(),
                "category {:?} has neither a content file nor subcategories",
                cat.label
            );
        }
    }

    #[test]
    fn labyrinth_has_a_page_for_every_lab_and_the_gatekeeper() {
        let labyrinth = JOURNAL_CATALOG
            .iter()
            .find(|c| c.label == "Labyrinth")
            .expect("Labyrinth category should exist");
        let labels: Vec<&str> = labyrinth.subcategories.iter().map(|s| s.label).collect();
        let numerals = ["I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX"];

        assert_eq!(labels.len(), numerals.len() + 2, "labels: {labels:?}");
        assert_eq!(labels[0], "Overview");
        for (i, numeral) in numerals.iter().enumerate() {
            let prefix = format!("Lab {numeral}: ");
            assert!(
                labels[i + 1].starts_with(&prefix),
                "expected {prefix:?} at position {}, found {:?}",
                i + 1,
                labels[i + 1]
            );
        }
        assert_eq!(labels.last(), Some(&"The Gatekeeper"));
    }

    /// Every named skill must have an Ability Stats row whose stats match the
    /// three attributes that actually govern it, so new skills or rebalanced
    /// stat triples can't silently drift from the journal.
    #[test]
    fn ability_stats_page_covers_every_skill() {
        const ABBREV: [&str; 5] = ["Brave", "Will", "Int", "Agi", "Str"];
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets/journal/ability_stats.md");
        let page = std::fs::read_to_string(path).expect("ability_stats.md should exist");
        for n in 0..mag_core::skills::MAX_SKILLS {
            let name = mag_core::skills::get_skill_name(n);
            if name.is_empty() {
                continue;
            }
            let mut attribs = mag_core::skills::get_skill_attribs(n);
            attribs.sort_unstable();
            let stats = attribs.map(|a| ABBREV[a]).join(" + ");
            let row = format!("| {name} | {stats} |");
            assert!(
                page.lines().any(|l| l.trim() == row),
                "ability_stats.md is missing or wrong for {name:?}: expected {row:?}"
            );
        }
    }

    #[test]
    fn category_labels_are_unique() {
        let mut labels: Vec<&str> = JOURNAL_CATALOG.iter().map(|c| c.label).collect();
        let original_len = labels.len();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), original_len);
    }

    /// Guards against the real bundling failure mode: a catalog entry
    /// pointing at a renamed/deleted `.md` file, which would otherwise
    /// silently fall back to "Content coming soon." in a shipped build with
    /// no build-time signal.
    #[test]
    fn all_content_files_exist_on_disk() {
        let journal_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/journal");
        for cat in JOURNAL_CATALOG {
            if let Some(file) = cat.content_file {
                assert!(
                    journal_dir.join(file).is_file(),
                    "category {:?} references missing content file {:?}",
                    cat.label,
                    file
                );
            }
            for sub in cat.subcategories {
                assert!(
                    journal_dir.join(sub.content_file).is_file(),
                    "subcategory {:?} (under {:?}) references missing content file {:?}",
                    sub.label,
                    cat.label,
                    sub.content_file
                );
            }
        }
    }
}
