//! The list of programs that are never ended.

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use crate::program::name;

const PLACES: [&str; 4] = [
    "/opt/homebrew/bin",
    "/opt/homebrew/sbin",
    "/usr/local/bin",
    "/usr/local/sbin",
];
const MOST_LINKS: usize = 20_000;

/// The entries, with what the links behind them lead to. Targets are only ever added: a program
/// that was started through a link keeps running when an update moves the link.
#[derive(Debug, Default)]
pub struct Never {
    entries: Vec<Entry>,
    places: Vec<PathBuf>,
    seen: Vec<Option<SystemTime>>,
}

#[derive(Debug)]
struct Entry {
    text: String,
    /// Real paths in lower case.
    targets: HashSet<String>,
}

impl Never {
    pub fn new(entries: &[String], home: Option<&Path>) -> Self {
        let mut places: Vec<PathBuf> = PLACES.iter().map(PathBuf::from).collect();
        places.extend(home.map(|home| home.join(".local/bin")));
        let mut never = Self {
            entries: entries
                .iter()
                .map(|text| Entry {
                    text: text.clone(),
                    targets: HashSet::new(),
                })
                .collect(),
            places,
            seen: Vec::new(),
        };
        never.refresh();
        never
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Follows the links again when something changed in one of the directories.
    pub fn refresh(&mut self) {
        let changed = |path: &Path| fs::metadata(path).and_then(|found| found.modified()).ok();
        let now: Vec<Option<SystemTime>> = self
            .places
            .iter()
            .map(|place| changed(place))
            .chain(
                self.entries
                    .iter()
                    .map(|entry| changed(entry.text.as_ref())),
            )
            .collect();
        if now == self.seen {
            return;
        }
        self.seen = now;
        for entry in &mut self.entries {
            entry.follow(&self.places);
        }
    }

    /// The paths on the list that do not exist, which is most likely a mistake.
    pub fn missing(&self) -> Vec<&str> {
        self.entries
            .iter()
            .filter(|entry| entry.is_path() && entry.targets.is_empty())
            .map(|entry| entry.text.as_str())
            .collect()
    }

    /// Whether an entry means a program with these paths, one now and maybe others before, that
    /// works for one of these applications.
    pub fn means(&self, command: &str, paths: &[PathBuf], owners: &[String]) -> bool {
        self.which(command, paths, owners).next().is_some()
    }

    /// The numbers of the entries that mean a program.
    pub fn which<'a>(
        &'a self,
        command: &'a str,
        paths: &'a [PathBuf],
        owners: &'a [String],
    ) -> impl Iterator<Item = usize> + 'a {
        let is_meant = move |entry: &Entry| {
            entry.means(command, None)
                || paths.iter().any(|path| entry.means(command, Some(path)))
                || owners.iter().any(|owner| entry.means(owner, None))
        };
        self.entries
            .iter()
            .enumerate()
            .filter(move |(_, entry)| is_meant(entry))
            .map(|(index, _)| index)
    }
}

impl Entry {
    fn is_path(&self) -> bool {
        self.text.contains('/')
    }

    fn follow(&mut self, places: &[PathBuf]) {
        let mut add = |path: &Path| {
            if let Ok(target) = fs::canonicalize(path) {
                self.targets.insert(target.to_string_lossy().to_lowercase());
            }
        };
        if !self.text.contains('/') {
            for place in places {
                add(&place.join(&self.text));
            }
            return;
        }
        let path = Path::new(&self.text);
        add(path);
        let Ok(directory) = fs::read_dir(path) else {
            return;
        };
        for child in directory.flatten().take(MOST_LINKS) {
            if child.file_type().is_ok_and(|kind| kind.is_symlink()) {
                add(&child.path());
            }
        }
    }

    /// A path, a directory above it, the name of the program or that of its application. Upper
    /// and lower case are the same.
    fn means(&self, command: &str, path: Option<&Path>) -> bool {
        let lower = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
        if path.is_some_and(|path| {
            let path = lower(path);
            self.targets.iter().any(|target| path.starts_with(target))
        }) {
            return true;
        }
        let entry = self.text.trim_end_matches('/').to_lowercase();
        if self.is_path() {
            return path.is_some_and(|path| lower(path).starts_with(&entry));
        }
        let entry = entry.strip_suffix(".app").unwrap_or(&entry);
        command.to_lowercase() == entry
            || name(command, path).to_lowercase() == entry
            || path.is_some_and(|path| {
                let path = lower(path);
                path.file_name().is_some_and(|name| name == entry)
                    || path.components().any(|part| {
                        matches!(part, Component::Normal(name)
                            if name.to_string_lossy().strip_suffix(".app") == Some(entry))
                    })
            })
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn means(entry: &str, command: &str, path: Option<&str>) -> bool {
        let paths: Vec<PathBuf> = path.iter().map(PathBuf::from).collect();
        Never::new(&[entry.into()], None).means(command, &paths, &[])
    }

    #[test]
    fn an_entry_means_a_program_an_application_or_a_path() {
        let app = "/Applications/Docker.app/Contents/MacOS/com.docker.backend";
        for (entry, command, path, meant) in [
            ("postgres", "postgres", None, true),
            ("Postgres", "x", Some("/opt/pg/bin/postgres"), true),
            ("post", "postgres", Some("/opt/pg/bin/postgres"), false),
            ("pg", "postgres", Some("/opt/pg/bin/postgres"), false),
            ("docker", "com.docker.back", Some(app), true),
            ("Docker.app", "com.docker.back", Some(app), true),
            ("com.docker.backend", "com.docker.back", Some(app), true),
            ("tool", "2.1.3", Some("/opt/tool/versions/2.1.3"), true),
            ("2.1.3", "2.1.3", Some("/opt/tool/versions/2.1.3"), true),
            ("versions", "2.1.3", Some("/opt/tool/versions/2.1.3"), false),
            ("/Applications/Docker.app/", "x", Some(app), true),
            ("/Applications/Dock", "x", Some(app), false),
            ("/applications", "x", Some(app), true),
            ("/Applications", "x", None, false),
        ] {
            assert_eq!(means(entry, command, path), meant, "{entry}");
        }
        let docker = Never::new(&["Docker".into()], None);
        assert!(docker.means("machine", &[], &["Docker".into()]));
        assert!(!docker.means("machine", &[], &["Other".into()]));
    }

    #[test]
    fn a_link_means_what_it_leads_to() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        for part in ["cellar/db/1/bin", "cellar/db/2/bin", ".local/bin"] {
            fs::create_dir_all(root.join(part)).unwrap();
        }
        for version in [1, 2] {
            fs::write(root.join(format!("cellar/db/{version}/bin/server")), "").unwrap();
        }
        let link = root.join(".local/bin/db");
        symlink("../../cellar/db/1/bin/server", &link).unwrap();
        let first = [root.join("cellar/db/1/bin/server")];
        let second = [root.join("cellar/db/2/bin/server")];

        for entry in [
            root.join(".local/bin").to_str().unwrap(),
            link.to_str().unwrap(),
            "db",
        ] {
            let _ = fs::remove_file(&link);
            symlink("../../cellar/db/1/bin/server", &link).unwrap();
            let mut never = Never::new(&[entry.into()], Some(&root));
            assert!(never.means("server", &first, &[]), "{entry}");
            assert!(!never.means("server", &second, &[]), "{entry}");
            fs::remove_file(&link).unwrap();
            symlink("../../cellar/db/2/bin/server", &link).unwrap();
            never.seen.clear();
            never.refresh();
            assert!(
                never.means("server", &second, &[]),
                "{entry} after an update"
            );
            assert!(never.means("server", &first, &[]), "{entry} still runs");
        }
    }

    #[test]
    fn a_path_that_does_not_exist_is_named() {
        let list = ["/nowhere/at/all", "/usr/bin", "nobody"].map(String::from);
        assert_eq!(Never::new(&list, None).missing(), ["/nowhere/at/all"]);
    }
}
