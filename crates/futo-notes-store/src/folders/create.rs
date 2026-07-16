use std::fs;
use std::path::Path;

use futo_notes_core::files::collision_key;
use futo_notes_model::sanitize_folder_path;

use crate::paths;
use crate::vault_projection;

pub(crate) fn create(root: &Path, raw: &str) -> Result<String, String> {
    let clean = sanitize_folder_path(raw);
    if clean.is_empty() {
        return Ok(String::new());
    }
    let existing = vault_projection::snapshot(root).folders;
    let mut prefix = String::new();
    let components = clean.split('/').collect::<Vec<_>>();
    for (index, component) in components.iter().enumerate() {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(component);
        let matching = existing
            .iter()
            .find(|folder| collision_key(folder) == collision_key(&prefix));
        if let Some(matching) = matching {
            let is_target = index + 1 == components.len();
            if is_target || matching != &prefix {
                return Err("folder already exists".to_owned());
            }
        }
    }
    let path = paths::folder_path(root, &clean)?;
    fs::create_dir_all(path).map_err(io_error)?;
    Ok(clean)
}

fn io_error(error: std::io::Error) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use crate::test_support::TestRoot;

    use super::*;

    #[test]
    fn duplicate_sibling_is_rejected_by_cross_platform_identity() {
        let root = TestRoot::new("folder-create");
        create(root.path(), "Work").unwrap();

        assert_eq!(
            create(root.path(), "work").unwrap_err(),
            "folder already exists"
        );
    }
}
