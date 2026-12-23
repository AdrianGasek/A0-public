use a0c::{ProjectCache, editor, project};
use serde_json::json;
use std::{fs, path::Path};

const LEAF: &str = "library leaf@v1 shared
fn shared x:i64 -> i64
  ret x
end
fn private -> i64
  ret 7
end";
const MAIN: &str = "import left.a0 left
import right.a0 right
fn main x:i64 -> i64
  a = call left x
  b = call right x
  total = add a b
  ret total
end";

fn diamond(root: &Path) {
    fs::write(root.join("leaf.a0"), LEAF).unwrap();
    for arm in ["left", "right"] {
        fs::write(
            root.join(format!("{arm}.a0")),
            format!("import leaf.a0 leaf@v1 shared\nfn {arm} x:i64 -> i64\n  y = call shared x\n  ret y\nend"),
        )
        .unwrap();
    }
    fs::write(root.join("main.a0"), MAIN).unwrap();
}

#[test]
fn private_edits_reuse_importers_but_changed_cost_and_effects_reach_the_diamond() {
    let dir = tempfile::tempdir().unwrap();
    diamond(dir.path());
    let root = dir.path().to_str().unwrap();
    let leaf = dir.path().join("leaf.a0");
    let mut cache = ProjectCache::default();
    let initial = cache.check(root, "main.a0").unwrap();
    let old_interfaces = cache.stats().interfaces.clone();
    assert_eq!(initial.inspect("main").unwrap()["max_steps"], 10);
    assert_eq!(cache.stats().checked.len(), 4);

    fs::write(&leaf, LEAF.replace("ret 7", "ret 8")).unwrap();
    let warm = cache.check(root, "main.a0").unwrap();
    let clean = project(root, "main.a0").unwrap();
    assert_eq!(cache.stats().checked, ["leaf.a0"]);
    assert_eq!(cache.stats().reused, ["left.a0", "right.a0", "main.a0"]);
    assert_eq!(cache.stats().interfaces, old_interfaces);
    assert_eq!(warm.rust(), clean.rust());
    assert_eq!(warm.revision(), clean.revision());

    fs::write(&leaf, LEAF.replace("ret x", "y = add x 1\n  ret y")).unwrap();
    let warm = cache.check(root, "main.a0").unwrap();
    let clean = project(root, "main.a0").unwrap();
    assert_eq!(cache.stats().checked, ["leaf.a0"]);
    for (name, old) in &old_interfaces {
        assert_ne!(&cache.stats().interfaces[name], old, "{name}");
    }
    let summary = warm.inspect("main").unwrap();
    assert_eq!(summary["max_steps"], 12);
    assert_eq!(summary, clean.inspect("main").unwrap());
    assert_eq!(warm.rust(), clean.rust());

    fs::write(
        &leaf,
        LEAF.replace("ret x", "note = read_file \"status\"\n  ret x"),
    )
    .unwrap();
    let warm = cache.check(root, "main.a0").unwrap();
    let clean = project(root, "main.a0").unwrap();
    assert_eq!(cache.stats().checked, ["leaf.a0"]);
    let summary = warm.inspect("main").unwrap();
    assert_eq!(summary["io"], json!(["file.read"]));
    assert_eq!(summary, clean.inspect("main").unwrap());
    assert_eq!(
        warm.executable("main", &["1".into()]).unwrap_err()["code"],
        "E_CAPABILITY"
    );
}

#[test]
fn rejected_changes_preserve_snapshot_and_match_clean_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    diamond(dir.path());
    let root = dir.path().to_str().unwrap();
    let leaf = dir.path().join("leaf.a0");
    let mut cache = ProjectCache::default();
    cache.check(root, "main.a0").unwrap();
    let interfaces = cache.stats().interfaces.clone();

    fs::write(
        &leaf,
        LEAF.replace("x:i64", "x:bool").replace("ret x", "ret 0"),
    )
    .unwrap();
    let warm = cache.check(root, "main.a0").err().unwrap();
    let clean = project(root, "main.a0").err().unwrap();
    assert_eq!(warm["code"], "E_TYPE");
    assert_eq!(warm, clean);
    assert_eq!(cache.stats().interfaces, interfaces);

    fs::rename(&leaf, dir.path().join("renamed.a0")).unwrap();
    let warm = cache.check(root, "main.a0").err().unwrap();
    assert_eq!(warm, project(root, "main.a0").err().unwrap());
    assert_eq!(cache.stats().interfaces, interfaces);

    fs::write(&leaf, LEAF).unwrap();
    cache.check(root, "main.a0").unwrap();
    assert!(cache.stats().checked.is_empty());
    assert_eq!(cache.stats().reused.len(), 4);
    assert_eq!(cache.stats().interfaces, interfaces);
}

#[test]
fn warm_project_matches_clean_after_rename_reordering_and_deletion() {
    let dir = tempfile::tempdir().unwrap();
    diamond(dir.path());
    let root = dir.path().to_str().unwrap();
    let entry = dir.path().join("main.a0");
    let mut cache = ProjectCache::default();
    cache.check(root, "main.a0").unwrap();

    fs::rename(dir.path().join("right.a0"), dir.path().join("renamed.a0")).unwrap();
    let reordered = MAIN.replace(
        "import left.a0 left\nimport right.a0 right",
        "import renamed.a0 right\nimport left.a0 left",
    );
    fs::write(&entry, &reordered).unwrap();
    let warm = cache.check(root, "main.a0").unwrap();
    let clean = project(root, "main.a0").unwrap();
    assert_eq!(warm.rust(), clean.rust());
    assert_eq!(
        warm.inspect("main").unwrap(),
        clean.inspect("main").unwrap()
    );
    assert!(cache.stats().interfaces.contains_key("renamed.a0"));
    assert!(!cache.stats().interfaces.contains_key("right.a0"));

    let single_arm = reordered
        .replace("import left.a0 left\n", "")
        .replace("call left x", "call right x");
    fs::write(&entry, single_arm).unwrap();
    fs::remove_file(dir.path().join("left.a0")).unwrap();
    let warm = cache.check(root, "main.a0").unwrap();
    let clean = project(root, "main.a0").unwrap();
    assert_eq!(warm.rust(), clean.rust());
    assert_eq!(warm.revision(), clean.revision());
    assert_eq!(warm.inspect("main").unwrap()["max_steps"], 10);
    assert!(!cache.stats().interfaces.contains_key("left.a0"));
}

#[test]
fn cached_editor_query_reuses_imports_and_matches_unsaved_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    diamond(dir.path());
    let root = dir.path().to_str().unwrap();
    let file = "main.a0";
    let mut cache = ProjectCache::default();
    let source = MAIN.replace("add a b", "sub a b");
    let first = cache.query(root, file, MAIN.into(), 1, (5, 2));
    assert_eq!(
        first,
        editor::query(Some((root, file)), MAIN.into(), 1, (5, 2))
    );
    let warm = cache.query(root, file, source.clone(), 2, (5, 2));
    let clean = editor::query(Some((root, file)), source, 2, (5, 2));
    assert_eq!(warm, clean);
    assert_eq!(cache.stats().checked, ["main.a0"]);
    assert_eq!(cache.stats().reused, ["leaf.a0", "left.a0", "right.a0"]);

    let broken = MAIN.replace("add a b", "add true b");
    let warm = cache.query(root, file, broken.clone(), 3, (5, 2));
    let clean = editor::query(Some((root, file)), broken, 3, (5, 2));
    assert_eq!(warm, clean);
    assert_eq!(warm["diagnostic"]["code"], "E_TYPE");
    assert_eq!(fs::read_to_string(dir.path().join(file)).unwrap(), MAIN);
}
