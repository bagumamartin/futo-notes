use std::collections::HashSet;
use std::fs;
use std::path::Path;

use futo_notes_core::files::{rename_through_temp, safe_appdata_path, write_atomic_text};

use crate::committed::{CommitResult, Committed};
use crate::contract::{BeforeWrite, FileChange};

pub(crate) struct MigrationResult {
    pub(crate) migrated: u32,
    pub(crate) warnings: Vec<String>,
}

struct MigrationCatalog {
    names: Vec<String>,
    occupied: HashSet<String>,
}

struct TextMigration {
    source_name: String,
    source: std::path::PathBuf,
    target_name: String,
    destination: std::path::PathBuf,
    change: FileChange,
}

pub(crate) fn migrate(
    root: &Path,
    before_write: &dyn BeforeWrite,
) -> CommitResult<MigrationResult> {
    let sentinel = match safe_appdata_path(root, ".txt-migration-done") {
        Ok(path) => path,
        Err(error) => {
            return Ok(Committed::unchanged(MigrationResult {
                migrated: 0,
                warnings: vec![error],
            }))
        }
    };
    if sentinel.exists() {
        return Ok(Committed::unchanged(MigrationResult {
            migrated: 0,
            warnings: Vec::new(),
        }));
    }
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries.filter_map(Result::ok).collect::<Vec<_>>(),
        Err(error) => {
            return Ok(Committed::unchanged(MigrationResult {
                migrated: 0,
                warnings: vec![io_error(error)],
            }))
        }
    };
    let mut committed = migrate_entries(root, before_write, entries);
    if let Err(error) = write_atomic_text(&sentinel, "1") {
        committed
            .result
            .warnings
            .push(format!("migration sentinel: {error}"));
    }
    Ok(committed)
}

fn migrate_entries(
    root: &Path,
    before_write: &dyn BeforeWrite,
    entries: Vec<fs::DirEntry>,
) -> Committed<MigrationResult> {
    let mut catalog = MigrationCatalog::from_entries(&entries);
    let mut warnings = Vec::new();
    let mut migrated = 0;
    let mut changes = Vec::new();
    for entry in entries {
        let Some(plan) = plan_text_migration(root, &entry, &catalog) else {
            continue;
        };
        before_write.before_write(std::slice::from_ref(&plan.change));
        match rename_through_temp(&plan.source, &plan.destination) {
            Ok(()) => {
                migrated += 1;
                catalog.record(plan.target_name);
                changes.push(plan.change);
            }
            Err(error) => warnings.push(format!("{}: {error}", plan.source_name)),
        }
    }
    Committed::new(MigrationResult { migrated, warnings }, changes)
}

fn plan_text_migration(
    root: &Path,
    entry: &fs::DirEntry,
    catalog: &MigrationCatalog,
) -> Option<TextMigration> {
    let source_name = entry.file_name().to_str()?.to_owned();
    if !entry.path().is_file() || !source_name.to_lowercase().ends_with(".txt") {
        return None;
    }
    let stem = &source_name[..source_name.len() - 4];
    let target_name = catalog.available_markdown_name(stem);
    Some(TextMigration {
        source: entry.path(),
        destination: root.join(&target_name),
        change: FileChange::Renamed {
            from: source_name.clone(),
            to: target_name.clone(),
        },
        source_name,
        target_name,
    })
}

impl MigrationCatalog {
    fn from_entries(entries: &[fs::DirEntry]) -> Self {
        let names = entries
            .iter()
            .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
            .collect::<Vec<_>>();
        let occupied = names.iter().map(|name| name.to_lowercase()).collect();
        Self { names, occupied }
    }

    fn available_markdown_name(&self, stem: &str) -> String {
        let direct = format!("{stem}.md");
        if !self.occupied.contains(&direct.to_lowercase()) {
            return direct;
        }
        let imported = format!("{stem} (imported).md");
        if !self.contains(&imported) {
            return imported;
        }
        (2u64..)
            .map(|suffix| format!("{stem} (imported {suffix}).md"))
            .find(|candidate| !self.contains(candidate))
            .expect("unbounded suffix sequence always yields a free filename")
    }

    fn contains(&self, candidate: &str) -> bool {
        self.occupied.contains(&candidate.to_lowercase())
            || self.names.iter().any(|name| name == candidate)
    }

    fn record(&mut self, name: String) {
        self.occupied.insert(name.to_lowercase());
        self.names.push(name);
    }
}

fn io_error(error: std::io::Error) -> String {
    error.to_string()
}
