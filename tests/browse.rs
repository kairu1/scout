//! Looking into a folder, against a real index: links, folders that
//! cannot be read, and rows the index knows but never offers.

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::PathBuf;

use scout::index::walk::{walk, WalkConfig};
use scout::index::write::batched_insert;
use scout::search;
use scout::ui::browse::{Listing, NO_ROW};

struct Tree(PathBuf);

impl Tree {
    fn new(tag: &str) -> Tree {
        let dir = std::env::temp_dir().join(format!("scout-look-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("tree/alpha/inner")).unwrap();
        Tree(dir.canonicalize().unwrap())
    }

    fn tree(&self) -> String {
        self.0.join("tree").display().to_string()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_link_to_a_folder_leads_to_the_real_one() {
    let t = Tree::new("link");
    symlink(t.0.join("tree/alpha"), t.0.join("tree/way")).unwrap();
    let listing = Listing::read("~/", &t.tree(), &|_| None).unwrap();
    let way = format!("{}/way", t.tree());
    assert_eq!(listing.text_for(&way).as_deref(), Some("~/way/"));
    let inside = Listing::read("~/way/", &t.tree(), &|_| None).unwrap();
    assert_eq!(inside.narrow("")[0].path, format!("{}/alpha/inner", t.tree()));
}

#[test]
fn a_folder_that_cannot_be_read_says_so() {
    let t = Tree::new("closed");
    let closed = t.0.join("tree/alpha");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    let readable_anyway = fs::read_dir(&closed).is_ok(); // root reads everything
    let listing = Listing::read("~/alpha/", &t.tree(), &|_| None);
    let below = Listing::read("~/alpha/inner/", &t.tree(), &|_| None);
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
    if readable_anyway {
        return;
    }
    assert!(listing.unwrap().refused.is_some());
    assert!(below.unwrap().refused.is_some());
}

/// A credential file is recorded for recon and never offered by a search.
/// Looked at in its folder it is there, as the row its findings hang on.
#[test]
fn a_credential_file_is_its_own_row() {
    let t = Tree::new("row");
    let tree = t.0.join("tree");
    fs::write(tree.join(".env"), "").unwrap();
    fs::write(tree.join("later.txt"), "").unwrap();
    let mut conn = scout::index::open(&t.0.join("index.db")).unwrap();
    batched_insert(&mut conn, &tree, walk(&WalkConfig::new(tree.clone())), 1000).unwrap();
    fs::write(tree.join("new.txt"), "").unwrap();

    let env = format!("{}/.env", t.tree());
    assert!(search::load_candidates(&conn).unwrap().iter().all(|c| c.path != env));
    let row_of = |path: &str| search::row_at(&conn, path).unwrap();
    let listing = Listing::read("~/", &t.tree(), &row_of).unwrap();
    let id = |name: &str| listing.narrow(name)[0].id;
    assert_ne!(id(".env"), NO_ROW);
    assert_ne!(id("later.txt"), NO_ROW);
    assert_eq!(id("new.txt"), NO_ROW, "not indexed yet");
    let credited = scout::index::frecency::record_visit(&conn, NO_ROW, 1_000).unwrap();
    assert!(!credited, "a visit to an unknown path is nobody's");
}
