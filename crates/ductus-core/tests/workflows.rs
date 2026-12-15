//! The GitHub workflows parse as YAML. GitHub refuses a workflow file it can't read without
//! running a single job: every push shows a failed run with no log, and `gh workflow run` says the
//! workflow has no `workflow_dispatch`. A step name with ": " in it (`demo (a period: a preview)`)
//! is enough, and nothing else in check.sh reads these files, so it went unnoticed for eight
//! branches (1.1.2 to 1.1.10).

use std::path::Path;

#[test]
fn every_workflow_parses() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows");
    let mut read = 0;
    for entry in std::fs::read_dir(&dir).expect("read .github/workflows") {
        let path = entry.expect("a workflow file").path();
        if !matches!(path.extension().and_then(|e| e.to_str()), Some("yml" | "yaml")) {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("read a workflow");
        let parsed: Result<serde_yaml_ng::Value, _> = serde_yaml_ng::from_str(&text);
        if let Err(e) = parsed {
            panic!(
                "{} isn't valid YAML, so GitHub won't run it: {e}\n(a step name with \": \" in it needs quotes)",
                path.display()
            );
        }
        read += 1;
    }
    assert!(read > 0, "no workflows found in {}", dir.display());
}
