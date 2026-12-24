//! A workflow copied from another repository can point at files that did not come with it.

use std::{fs, path::Path};

#[test]
fn workflows_only_reference_files_that_exist() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for entry in fs::read_dir(root.join(".github/workflows")).unwrap() {
        let path = entry.unwrap().path();
        let workflow = fs::read_to_string(&path).unwrap();
        for word in workflow.split(|c: char| c.is_whitespace() || "'\"=".contains(c)) {
            if word.starts_with(".github/") {
                assert!(
                    root.join(word).exists(),
                    "{} needs {word}, which is missing",
                    path.display()
                );
            }
        }
    }
}
