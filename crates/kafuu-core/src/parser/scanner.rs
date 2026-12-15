//! Deterministic, `.gitignore`-aware parallel workspace file scanner.

use crate::error::{KafuuError, KafuuResult};
use crate::normalize_rel_path;
use crate::parser::SourceLanguage;
use ignore::WalkBuilder;
use std::path::{Path, PathBuf};

const SKIPPED_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "bin",
    "obj",
    "dist",
    "build",
    "coverage",
    ".git",
    ".kafuu",
    "migrations",
    "Migrations",
];

/// A discovered source file inside the workspace ready for static extraction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedSourceFile {
    /// Absolute filesystem path to the source file.
    pub abs_path: PathBuf,
    /// Workspace-relative forward-slash path.
    pub rel_path: String,
    /// Detected programming language.
    pub language: SourceLanguage,
}

fn classify_source_file(file_name: &str) -> Option<SourceLanguage> {
    if file_name.ends_with(".cs") {
        if file_name.ends_with(".g.cs")
            || file_name.ends_with(".designer.cs")
            || file_name.ends_with(".Designer.cs")
            || file_name.ends_with("AssemblyInfo.cs")
        {
            return None;
        }
        return Some(SourceLanguage::CSharp);
    }

    if file_name.ends_with(".ts") {
        if file_name.ends_with(".d.ts")
            || file_name.ends_with(".spec.ts")
            || file_name.ends_with(".test.ts")
            || file_name.ends_with(".e2e-spec.ts")
        {
            return None;
        }
        return Some(SourceLanguage::TypeScript);
    }

    None
}

/// Scans `workspace_root` for supported `.cs` and `.ts` source files, respecting `.gitignore`
/// and returning results sorted lexicographically by `rel_path`.
pub fn scan_workspace_files(workspace_root: &Path) -> KafuuResult<Vec<ScannedSourceFile>> {
    if !workspace_root.is_dir() {
        return Err(KafuuError::InvalidWorkspace {
            path: workspace_root.to_path_buf(),
            reason: "workspace root does not exist or is not a directory".to_string(),
        });
    }

    let mut files = Vec::new();
    let walker = WalkBuilder::new(workspace_root)
        .standard_filters(true)
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            if entry.file_type().is_some_and(|ft| ft.is_dir()) {
                let name = entry.file_name().to_string_lossy();
                return !SKIPPED_DIRS.contains(&name.as_ref());
            }
            true
        })
        .build();

    for entry_res in walker {
        let entry = match entry_res {
            Ok(e) => e,
            Err(err) => {
                tracing::warn!(error = %err, "workspace walker error; skipping entry");
                continue;
            }
        };

        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }

        let file_name = entry.file_name().to_string_lossy();
        let Some(language) = classify_source_file(&file_name) else {
            continue;
        };

        let abs_path = entry.into_path();
        let rel_path = normalize_rel_path(workspace_root, &abs_path);
        files.push(ScannedSourceFile {
            abs_path,
            rel_path,
            language,
        });
    }

    files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn scanner_respects_gitignore_filters_generated_files_and_sorts() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();

        // Initialize .git so ignore::WalkBuilder applies .gitignore
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".gitignore"), "ignored_dir/\n").unwrap();

        fs::create_dir_all(root.join("src/Controllers")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(root.join("obj/Debug")).unwrap();
        fs::create_dir_all(root.join("ignored_dir")).unwrap();

        fs::write(
            root.join("src/Controllers/OrdersController.cs"),
            "class OrdersController {}",
        )
        .unwrap();
        fs::write(root.join("src/orders.service.ts"), "export class S {}").unwrap();
        fs::write(root.join("src/types.d.ts"), "declare module 'x' {}").unwrap();
        fs::write(root.join("src/orders.spec.ts"), "describe('x', () => {})").unwrap();
        fs::write(root.join("src/Orders.g.cs"), "// generated").unwrap();
        fs::write(root.join("node_modules/pkg/foo.ts"), "export {}").unwrap();
        fs::write(root.join("obj/Debug/foo.cs"), "class Foo {}").unwrap();
        fs::write(root.join("ignored_dir/secret.ts"), "export {}").unwrap();

        let scanned = scan_workspace_files(root).unwrap();
        let rels: Vec<&str> = scanned.iter().map(|f| f.rel_path.as_str()).collect();
        assert_eq!(
            rels,
            vec![
                "src/Controllers/OrdersController.cs",
                "src/orders.service.ts",
            ]
        );
        assert_eq!(scanned[0].language, SourceLanguage::CSharp);
        assert_eq!(scanned[1].language, SourceLanguage::TypeScript);
    }

    #[test]
    fn scanner_rejects_missing_workspace_dir() {
        let err = scan_workspace_files(Path::new("/nonexistent/kafuu/path")).unwrap_err();
        assert!(matches!(err, KafuuError::InvalidWorkspace { .. }));
    }
}
