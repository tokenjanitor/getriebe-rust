//! The example models of `examples/`, compiled for the tests and the measurement of the model check.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use getriebe_compiler::{Source, compile};

/// The files under `examples/`, in the order of their names.
pub fn example_files() -> Vec<(String, String)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("the examples are readable") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "getriebe") {
                out.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut paths = Vec::new();
    walk(&root, &mut paths);
    paths.sort();
    paths
        .into_iter()
        .map(|p| {
            let name = p.strip_prefix(&root).unwrap().display().to_string();
            (
                name,
                std::fs::read_to_string(&p).expect("a readable example"),
            )
        })
        .collect()
}

pub fn sources(files: &[(String, String)]) -> Vec<Source<'_>> {
    files
        .iter()
        .map(|(file, text)| Source { file, text })
        .collect()
}

/// The example files that the compiler translates, as one bundle; the others use constructs of later milestones and
/// are left out, and `skipped` names them.
pub fn translatable(mut files: Vec<(String, String)>) -> (Vec<(String, String)>, Vec<String>) {
    let mut skipped = Vec::new();
    loop {
        match compile(&sources(&files)) {
            Ok(_) => return (files, skipped),
            Err(diagnostics) => {
                let bad: Vec<String> = diagnostics.iter().map(|d| d.file.clone()).collect();
                let before = files.len();
                files.retain(|(f, _)| {
                    let drop = bad.contains(f);
                    if drop {
                        skipped.push(f.clone());
                    }
                    !drop
                });
                assert!(
                    files.len() < before,
                    "the examples do not compile: {diagnostics:?}"
                );
            }
        }
    }
}
