//! Local secrets (spec 0012): values the person gives Igris on this
//! machine, kept by the operating system's store (or a file of this
//! machine's state where there is none), and their descriptions, typed
//! workspace files that hold no value.

use crate::application::{space, space_sync};
use crate::domain::peer::is_plain_name;
use crate::domain::space::{CATALOG, FileType, SCHEMA, Scope};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Largest value kept, in bytes: Windows keeps at most 2560 bytes per
/// credential, and a value may be stored as UTF-16.
pub const VALUE_LIMIT: usize = 1024;

/// Why a store could not do what was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// This machine has no such store (no session bus, say): use the file.
    Unavailable(String),
    Failed(String),
}

/// Where values are kept: the operating system's store, or the file of
/// this machine's state.
pub trait Keystore {
    fn set(&self, id: &str, value: &str) -> Result<(), StoreError>;
    fn get(&self, id: &str) -> Result<Option<String>, StoreError>;
    /// Removing a value that is not there is not an error.
    fn remove(&self, id: &str) -> Result<(), StoreError>;
}

/// The kind of a secret that is an SSH private key (spec 0028 A3): never
/// given as a variable, used by `igris ssh`.
pub const SSH_KEY: &str = "ssh-key";

/// What a new secret's description says; `scope`, `env`, `description`,
/// and `kind` are used only when the workspace has no description yet.
#[derive(Debug, Clone, Default)]
pub struct Description {
    pub id: String,
    pub scope: Option<String>,
    pub env: Option<String>,
    pub description: Option<String>,
    /// `ssh-key`, or none for a value given as a variable.
    pub kind: Option<String>,
}

/// Where a value went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kept {
    Os,
    File,
}

/// What `set` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Set {
    pub store: Kept,
    /// The description written, relative to the workspace, when there was
    /// none.
    pub described: Option<String>,
    pub commit: Option<String>,
}

/// Whether this machine holds a described secret's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Present,
    Missing,
    /// Present, in the file of this machine's state.
    FileStore,
}

/// One described secret, never its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Listed {
    pub id: String,
    pub scope: String,
    pub env: Option<String>,
    pub description: Option<String>,
    /// The description, relative to the workspace.
    pub path: String,
    pub state: State,
    /// `ssh-key`, or none for a value given as a variable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// An ssh-key's public key fingerprint, when this machine holds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Index {
    #[serde(default)]
    secrets: Vec<Indexed>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Indexed {
    id: String,
    store: Kept,
    /// The scope and variable the description gave when the person set the
    /// value: a secret is given only while its description still says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    env: Option<String>,
    /// An ssh-key's public key, `<type> <base64>`: not secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    public: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Values {
    #[serde(default)]
    values: BTreeMap<String, String>,
}

impl std::fmt::Debug for Values {
    /// Never the values, even in a debug print.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Values")
            .field("ids", &self.values.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Changes to this machine's secrets happen one at a time in a process:
/// the daemon serves several requests at once.
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// How long a change waits for another process holding the secrets lock.
const LOCK_WAIT: Duration = Duration::from_secs(10);
const LOCK_NAME: &str = ".lock";

/// An exclusive OS file lock on this machine's secrets folder, held across
/// the whole read-modify-write of the index and the value store. The CLI and
/// the daemon are separate processes: an in-process mutex cannot serialize
/// them.
#[derive(Debug)]
struct SecretsLock {
    file: fs::File,
}

impl SecretsLock {
    fn acquire(state: &Path) -> Result<Self, String> {
        Self::acquire_for(state, LOCK_WAIT)
    }

    fn acquire_for(state: &Path, wait: Duration) -> Result<Self, String> {
        let file = open_lock(state)?;
        let deadline = Instant::now() + wait;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(SecretsLock { file }),
                Err(fs::TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        return Err(format!(
                            "this machine's secrets are locked by another process (waited {} seconds); try again in a moment",
                            wait.as_secs()
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(fs::TryLockError::Error(error)) if error.kind() == ErrorKind::Interrupted => {
                    continue;
                }
                Err(fs::TryLockError::Error(error)) => {
                    return Err(format!(
                        "cannot lock {}: {error}",
                        folder(state).join(LOCK_NAME).display()
                    ));
                }
            }
        }
    }
}

impl Drop for SecretsLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Opens the lock file in the secrets folder, never following a link and
/// with the same restrictive permissions as the store.
fn open_lock(state: &Path) -> Result<fs::File, String> {
    let dir = folder(state);
    if let Ok(metadata) = fs::symlink_metadata(&dir)
        && !metadata.is_dir()
    {
        return Err(format!(
            "{} is a link: Igris keeps secrets only in a real folder",
            dir.display()
        ));
    }
    fs::create_dir_all(&dir)
        .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    if !fs::symlink_metadata(&dir).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(format!(
            "{} is a link: Igris keeps secrets only in a real folder",
            dir.display()
        ));
    }
    let path = dir.join(LOCK_NAME);
    let mut options = fs::OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.create_new(true);
    let file = match options.open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            if !fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
                return Err(format!(
                    "{} is a link: Igris does not lock through it",
                    path.display()
                ));
            }
            options
                .create_new(false)
                .open(&path)
                .map_err(|error| format!("cannot lock {}: {error}", path.display()))?
        }
        Err(error) => {
            return Err(format!("cannot lock {}: {error}", path.display()));
        }
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("cannot protect {}: {error}", path.display()))?;
    }
    Ok(file)
}

/// The file store: values in this machine's state, readable only by the
/// user where the system allows saying so.
pub struct FileStore {
    state: PathBuf,
    path: PathBuf,
}

impl FileStore {
    pub fn new(state: &Path) -> Self {
        FileStore {
            state: state.to_path_buf(),
            path: folder(state).join("values.toml"),
        }
    }

    fn load(&self) -> Result<Values, StoreError> {
        match fs::read_to_string(&self.path) {
            Ok(text) => toml::from_str(&text).map_err(|error| {
                StoreError::Failed(format!("{}: {}", self.path.display(), error.message()))
            }),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Values::default()),
            Err(error) => Err(StoreError::Failed(format!(
                "cannot read {}: {error}",
                self.path.display()
            ))),
        }
    }

    fn save(&self, values: &Values) -> Result<(), StoreError> {
        let text =
            toml::to_string(values).map_err(|error| StoreError::Failed(error.to_string()))?;
        write_private(&self.path, &text).map_err(StoreError::Failed)
    }

    /// Changes made while the caller already holds `SecretsLock`.
    fn set_locked(&self, id: &str, value: &str) -> Result<(), StoreError> {
        let mut values = self.load()?;
        values.values.insert(id.to_owned(), value.to_owned());
        self.save(&values)
    }

    fn remove_locked(&self, id: &str) -> Result<(), StoreError> {
        let mut values = self.load()?;
        if values.values.remove(id).is_some() {
            self.save(&values)?;
        }
        Ok(())
    }
}

impl Keystore for FileStore {
    fn set(&self, id: &str, value: &str) -> Result<(), StoreError> {
        let _lock = SecretsLock::acquire(&self.state).map_err(StoreError::Failed)?;
        self.set_locked(id, value)
    }

    fn get(&self, id: &str) -> Result<Option<String>, StoreError> {
        Ok(self.load()?.values.get(id).cloned())
    }

    fn remove(&self, id: &str) -> Result<(), StoreError> {
        let _lock = SecretsLock::acquire(&self.state).map_err(StoreError::Failed)?;
        self.remove_locked(id)
    }
}

/// This machine's secrets folder, in its state, never in a workspace.
pub fn folder(state: &Path) -> PathBuf {
    state.join("secrets")
}

/// Keeps `value` for the secret `wanted.id` in `os`, or in the file store
/// when this machine has no OS store, and writes and commits its
/// description when the workspace at `root` has none.
pub fn set(
    root: &Path,
    state: &Path,
    os: &dyn Keystore,
    wanted: &Description,
    value: &str,
    machine: &str,
) -> Result<Set, String> {
    let id = &wanted.id;
    if !value.is_empty() {
        let carries = |text: &str| {
            text.contains(value)
                || crate::domain::redact::Redactor::new(&[("v".to_owned(), value.to_owned())])
                    .redact(text)
                    != text
        };
        if carries(id)
            || [&wanted.scope, &wanted.env]
                .into_iter()
                .flatten()
                .any(|text| carries(text))
        {
            return Err(
                "the id, scope, or variable holds the value: give the value only as the value"
                    .to_owned(),
            );
        }
        if wanted.description.as_deref().is_some_and(carries) {
            return Err(
                "the description holds the value: describe the secret without it".to_owned(),
            );
        }
    }
    if !is_plain_name(id) {
        return Err(format!("id `{id}` must be a plain name"));
    }
    if let Some(kind) = wanted.kind.as_deref()
        && kind != SSH_KEY
        && kind != "value"
    {
        return Err(format!(
            "kind `{kind}`: a secret is a `value` (the default) or an `{SSH_KEY}`"
        ));
    }
    if value.is_empty() || value.contains('\0') {
        return Err("the value is empty".to_owned());
    }
    let shortest = crate::domain::redact::MIN_VALUE_LEN;
    if value.len() < shortest {
        return Err(format!(
            "the value is shorter than {shortest} bytes: Igris could not hide it from a task's output"
        ));
    }
    if value.len() > VALUE_LIMIT {
        return Err(format!(
            "the value is longer than {VALUE_LIMIT} bytes: keep a file of that size outside Igris and give its path in a secret instead"
        ));
    }
    outside_workspace(root, state)?;
    let _alone = one_at_a_time();
    let _lock = SecretsLock::acquire(state)?;
    space::check(root)?;
    let entries = space::entries(root)?;
    let existing = entries
        .iter()
        .find(|entry| entry.file_type == FileType::Secret && entry.id.as_deref() == Some(id));
    // Everything is checked before anything is kept.
    let new_description = match existing {
        Some(_) => None,
        None => Some(describe(&entries, wanted)?),
    };
    let kind = match existing {
        Some(entry) => read_description(root, &entry.path).and_then(|read| read.kind),
        None => wanted.kind.clone(),
    };
    let public = match kind.as_deref() {
        Some(SSH_KEY) => Some(crate::domain::ssh::public_key(value)?.line),
        _ => None,
    };
    let mut set = Set {
        store: Kept::Os,
        described: None,
        commit: None,
    };
    if let Some((path, text)) = &new_description {
        let path = path.clone();
        let file = root.join(&path);
        if !inside(&path) || !unlinked(root, &path) {
            return Err(format!(
                "{path}: its folder leads out of the workspace through a link"
            ));
        }
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        if fs::symlink_metadata(&file).is_ok() {
            return Err(format!("{path} already exists; give the secret another id"));
        }
        let real_root = fs::canonicalize(root).map_err(|error| error.to_string())?;
        let real_parent = file
            .parent()
            .and_then(|parent| fs::canonicalize(parent).ok())
            .ok_or_else(|| format!("cannot resolve the folder of {path}"))?;
        if !real_parent.starts_with(&real_root) {
            return Err(format!(
                "{path}: its folder leads out of the workspace through a link"
            ));
        }
        fs::write(&file, text).map_err(|error| format!("cannot write {path}: {error}"))?;
        let scan = space::check(root)?;
        if let Some(problem) = scan.problems.iter().find(|problem| problem.path == path) {
            let _ = fs::remove_file(&file);
            space::check(root)?;
            return Err(format!("{path}: {}", problem.message));
        }
        // The description first: a value is never kept for a secret whose
        // description did not go in.
        set.commit = space_sync::commit_paths(
            root,
            machine,
            &[path.clone(), CATALOG.to_owned()],
            &format!("igris: describe secret {id}"),
        )?;
        set.described = Some(path.clone());
        let agreed = read_description(root, &path).unwrap_or_default();
        set.store = keep(state, os, id, value, agreed, public)?;
    } else {
        let path = existing.map(|entry| entry.path.clone()).unwrap_or_default();
        let agreed = read_description(root, &path)
            .ok_or_else(|| format!("cannot read the description of `{id}` at {path}"))?;
        set.store = keep(state, os, id, value, agreed, public)?;
    }
    Ok(set)
}

/// The public key of ssh-key `id` on this machine, `<type> <base64>`.
pub fn public_key(state: &Path, id: &str) -> Result<Option<String>, String> {
    Ok(load_index(state)?
        .secrets
        .into_iter()
        .find(|known| known.id == id)
        .and_then(|known| known.public))
}

/// The value of `id` on this machine, for a process Igris launches.
pub fn value(state: &Path, os: &dyn Keystore, id: &str) -> Result<Option<String>, String> {
    let Some(indexed) = load_index(state)?
        .secrets
        .into_iter()
        .find(|known| known.id == id)
    else {
        return Ok(None);
    };
    let found = match indexed.store {
        Kept::Os => os.get(id),
        Kept::File => FileStore::new(state).get(id),
    };
    match found {
        Ok(value) => Ok(value),
        Err(StoreError::Unavailable(_)) => Ok(None),
        Err(StoreError::Failed(message)) => Err(message),
    }
}

/// The secrets the workspace describes, and whether this machine holds
/// each value. Never a value.
pub fn list(root: &Path, state: &Path, os: &dyn Keystore) -> Result<Vec<Listed>, String> {
    let index = load_index(state)?;
    let mut listed = Vec::new();
    for (path, id, read) in described(root)? {
        let state = match index.secrets.iter().find(|known| known.id == id) {
            Some(Indexed {
                store: Kept::Os, ..
            }) => match os.get(&id) {
                Ok(Some(_)) => State::Present,
                _ => State::Missing,
            },
            Some(Indexed {
                store: Kept::File, ..
            }) => match FileStore::new(state).get(&id) {
                Ok(Some(_)) => State::FileStore,
                _ => State::Missing,
            },
            None => State::Missing,
        };
        let fingerprint = index
            .secrets
            .iter()
            .find(|known| known.id == id)
            .and_then(|known| known.public.as_deref())
            .and_then(|line| crate::domain::ssh::fingerprint(line).ok())
            .filter(|_| state != State::Missing);
        listed.push(Listed {
            scope: read.scope.unwrap_or_else(|| "all".to_owned()),
            env: read.env,
            description: read.description,
            kind: read.kind,
            fingerprint,
            path,
            id,
            state,
        });
    }
    listed.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(listed)
}

/// What a description file says, read without following a link.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Read {
    scope: Option<String>,
    env: Option<String>,
    description: Option<String>,
    kind: Option<String>,
}

/// The secret descriptions of the workspace: path, id, and what each says.
/// Each described secret's id and the variable it is given in.
pub fn variables(root: &Path) -> Result<Vec<(String, String)>, String> {
    Ok(described(root)?
        .into_iter()
        .filter_map(|(_, id, read)| read.env.map(|env| (id, env)))
        .collect())
}

fn described(root: &Path) -> Result<Vec<(String, String, Read)>, String> {
    let mut found = Vec::new();
    for entry in space::entries(root)? {
        if entry.file_type != FileType::Secret || !inside(&entry.path) {
            continue;
        }
        let Some(id) = entry.id.clone() else { continue };
        let read = read_description(root, &entry.path).unwrap_or_default();
        found.push((entry.path, id, read));
    }
    found.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(found)
}

fn read_description(root: &Path, path: &str) -> Option<Read> {
    let table: toml::Table = toml::from_str(&read_unlinked(root, path)?).ok()?;
    let text_of = |key: &str| {
        table
            .get(key)
            .and_then(toml::Value::as_str)
            .map(str::to_owned)
    };
    Some(Read {
        scope: text_of("scope"),
        env: text_of("env"),
        description: text_of("description"),
        kind: text_of("kind"),
    })
}

/// Whether no part of `path` under `root` that exists is a link.
fn unlinked(root: &Path, path: &str) -> bool {
    let mut current = root.to_path_buf();
    for part in Path::new(path).components() {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => return false,
            Ok(_) => {}
            Err(_) => return true,
        }
    }
    true
}

/// The text of the workspace file at `path`, unless the path is not plain
/// or any part of it is a link.
fn read_unlinked(root: &Path, path: &str) -> Option<String> {
    if !inside(path) {
        return None;
    }
    let mut current = root.to_path_buf();
    for part in Path::new(path).components() {
        current.push(part);
        if fs::symlink_metadata(&current)
            .ok()?
            .file_type()
            .is_symlink()
        {
            return None;
        }
    }
    fs::read_to_string(current).ok()
}

/// A secret given to a process Igris launches: its variable and value.
#[derive(Clone, PartialEq, Eq)]
pub struct Given {
    pub id: String,
    pub env: String,
    pub value: String,
}

impl std::fmt::Debug for Given {
    /// Never the value, even in a debug print.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Given")
            .field("id", &self.id)
            .field("env", &self.env)
            .finish_non_exhaustive()
    }
}

/// What a launch receives: the secrets given, and why any in scope was not.
#[derive(Debug, Default)]
pub struct Gift {
    pub given: Vec<Given>,
    pub notes: Vec<String>,
}

/// The secrets present on this machine whose scope covers `project`: the
/// project itself, the context or organization its workspace file names,
/// or `all`. A secret scoped elsewhere is never read; one whose description
/// changed scope or variable since its value was set is not given.
pub fn for_project(
    root: &Path,
    state: &Path,
    os: &dyn Keystore,
    project: &crate::domain::registry::Project,
) -> Result<Gift, String> {
    for_place(root, state, os, Some(project))
}

/// [`for_project`] outside any project: only the secrets scoped `all`.
pub fn for_place(
    root: &Path,
    state: &Path,
    os: &dyn Keystore,
    project: Option<&crate::domain::registry::Project>,
) -> Result<Gift, String> {
    let index = load_index(state)?;
    // A context place (spec 0027 C2) is no workspace project: it is
    // covered by its context's scope, whichever kind names it.
    let place = project.filter(|project| crate::application::context::is_context_place(project));
    let owner = match project {
        Some(project) if place.is_none() => owner_of(root, &project.id)?,
        _ => None,
    };
    let mut gift = Gift::default();
    for (_, id, read) in described(root)? {
        let Some(scope) = read.scope.clone() else {
            continue;
        };
        if !covers(&scope, project, owner.as_ref()) {
            continue;
        }
        let Some(indexed) = index.secrets.iter().find(|known| known.id == id) else {
            continue;
        };
        let Some(env) = read.env.clone() else {
            continue;
        };
        if indexed.scope.as_deref() != Some(scope.as_str())
            || indexed.env.as_deref() != Some(env.as_str())
        {
            gift.notes.push(format!(
                "{id}: its description changed since its value was set; run `igris secret set {id}` to agree to it"
            ));
            continue;
        }
        let found = match indexed.store {
            Kept::Os => os.get(&id),
            Kept::File => FileStore::new(state).get(&id),
        };
        match found {
            Ok(Some(value)) => gift.given.push(Given { id, env, value }),
            Ok(None) | Err(StoreError::Unavailable(_)) => {}
            Err(StoreError::Failed(message)) => gift.notes.push(format!("{id}: {message}")),
        }
    }
    Ok(gift)
}

/// Whether a secret of `scope` is given in `project`, whose workspace file
/// names `owner`; a context place is covered by its context's scope.
fn covers(
    scope: &str,
    project: Option<&crate::domain::registry::Project>,
    owner: Option<&Scope>,
) -> bool {
    let place = project.filter(|project| crate::application::context::is_context_place(project));
    match Scope::parse(scope) {
        Ok(Scope::All) => true,
        Ok(Scope::Project(target)) => project.is_some_and(|project| target == project.id),
        Ok(Scope::Context(id) | Scope::Organization(id)) if place.is_some() => {
            place.is_some_and(|place| place.organization == id)
        }
        Ok(other) => owner == Some(&other),
        Err(_) => false,
    }
}

/// Where a kit comes from, which bounds the secrets it may receive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KitOrigin<'a> {
    /// The person's workspace or project.
    Own,
    /// Shared by an organization: only that organization's secrets.
    Organization(&'a str),
    /// Added from another workspace: never a secret scoped `all`.
    Elsewhere,
}

impl KitOrigin<'_> {
    /// Whether a kit from here may have what is scoped `scope`: the
    /// person's own kit anything; an organization's only that
    /// organization's; another workspace's nothing scoped `all`.
    pub fn allows(self, scope: &str) -> bool {
        match (self, Scope::parse(scope)) {
            (KitOrigin::Own, _) => true,
            (KitOrigin::Organization(org), Ok(Scope::Context(id) | Scope::Organization(id))) => {
                id == org
            }
            (KitOrigin::Organization(_), _) => false,
            (KitOrigin::Elsewhere, parsed) => parsed.is_ok_and(|parsed| parsed != Scope::All),
        }
    }

    /// Where the kit comes from, for messages.
    pub fn text(self) -> String {
        match self {
            KitOrigin::Organization(org) => format!("shared by {org}"),
            _ => "from another workspace".to_owned(),
        }
    }
}

/// The secrets a kit listing `wanted` receives for a call at `place`
/// (spec 0028 A2); refused when one is not declared, is scoped elsewhere,
/// lies outside what a kit from `origin` may receive, or has no value here.
pub fn for_kit(
    root: &Path,
    state: &Path,
    os: &dyn Keystore,
    place: Option<&crate::domain::registry::Project>,
    wanted: &[String],
    origin: KitOrigin<'_>,
) -> Result<Vec<Given>, String> {
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let declared = described(root)?;
    let owner = match place {
        Some(project) if !crate::application::context::is_context_place(project) => {
            owner_of(root, &project.id)?
        }
        _ => None,
    };
    let gift = for_place(root, state, os, place)?;
    let mut given = Vec::new();
    for id in wanted {
        let read = declared
            .iter()
            .find(|(_, known, _)| known == id)
            .map(|(_, _, read)| read)
            .ok_or_else(|| {
                format!("the kit wants secret `{id}`, which is not declared: igris secret set {id} --env NAME")
            })?;
        let scope = read.scope.clone().unwrap_or_else(|| "all".to_owned());
        if !origin.allows(&scope) {
            return Err(format!(
                "secret `{id}` has scope {scope}: a kit {} may not receive it",
                origin.text()
            ));
        }
        if !covers(&scope, place, owner.as_ref()) {
            return Err(format!(
                "secret `{id}` has scope {scope}: not given {}",
                place_text(place)
            ));
        }
        match gift.given.iter().find(|secret| &secret.id == id) {
            Some(secret) => given.push(secret.clone()),
            None => {
                let note = gift
                    .notes
                    .iter()
                    .find(|note| note.starts_with(&format!("{id}:")))
                    .map(|note| format!(" ({note})"))
                    .unwrap_or_default();
                return Err(format!(
                    "secret `{id}` has no value on this machine{note}: igris secret set {id}"
                ));
            }
        }
    }
    Ok(given)
}

/// The private key of ssh-key secret `id` (spec 0028 A3), read as `secret
/// run` gives a secret: its scope covers `place`, it was set under the
/// scope its description still names, and this machine has it.
pub fn ssh_key(
    root: &Path,
    state: &Path,
    os: &dyn Keystore,
    place: Option<&crate::domain::registry::Project>,
    id: &str,
) -> Result<String, String> {
    let read = described(root)?
        .into_iter()
        .find(|(_, known, _)| known == id)
        .map(|(_, _, read)| read)
        .ok_or_else(|| format!("no secret `{id}`: igris secret set {id} --kind ssh-key"))?;
    if read.kind.as_deref() != Some(SSH_KEY) {
        return Err(format!(
            "secret `{id}` is not an ssh-key: igris secret set ID --kind ssh-key"
        ));
    }
    let scope = read.scope.unwrap_or_else(|| "all".to_owned());
    if !covers_place(root, &scope, place)? {
        return Err(format!(
            "secret `{id}` has scope {scope}: not given {}",
            place_text(place)
        ));
    }
    let missing = || {
        format!("secret `{id}` has no value on this machine: igris secret set {id} --kind ssh-key")
    };
    let index = load_index(state)?;
    let indexed = index
        .secrets
        .iter()
        .find(|known| known.id == id)
        .ok_or_else(missing)?;
    if indexed.scope.as_deref() != Some(scope.as_str()) {
        return Err(format!(
            "secret `{id}`: its description changed since its value was set; run `igris secret set {id}` to agree to it"
        ));
    }
    let found = match indexed.store {
        Kept::Os => os.get(id),
        Kept::File => FileStore::new(state).get(id),
    };
    match found {
        Ok(Some(value)) => Ok(value),
        Ok(None) | Err(StoreError::Unavailable(_)) => Err(missing()),
        Err(StoreError::Failed(message)) => Err(format!("secret `{id}`: {message}")),
    }
}

/// Whether something of `scope` is given in `place`, as a secret is.
pub(crate) fn covers_place(
    root: &Path,
    scope: &str,
    place: Option<&crate::domain::registry::Project>,
) -> Result<bool, String> {
    let owner = match place {
        Some(project) if !crate::application::context::is_context_place(project) => {
            owner_of(root, &project.id)?
        }
        _ => None,
    };
    Ok(covers(scope, place, owner.as_ref()))
}

/// Where a call happens, for messages.
pub(crate) fn place_text(place: Option<&crate::domain::registry::Project>) -> String {
    match place {
        None => "outside any project".to_owned(),
        Some(place) if crate::application::context::is_context_place(place) => {
            format!("in context {}", place.organization)
        }
        Some(project) => format!("in project {}", project.id),
    }
}

/// The context or organization the workspace file of project `id` names.
fn owner_of(root: &Path, id: &str) -> Result<Option<Scope>, String> {
    for entry in space::entries(root)? {
        if entry.file_type != FileType::Project || entry.id.as_deref() != Some(id) {
            continue;
        }
        let Some(file) = read_unlinked(root, &entry.path)
            .and_then(|text| toml::from_str::<crate::domain::space::ProjectFile>(&text).ok())
        else {
            continue;
        };
        return Ok(match (file.organization, file.context) {
            (Some(organization), _) => Some(Scope::Organization(organization)),
            (None, Some(context)) => Some(Scope::Context(context)),
            (None, None) => None,
        });
    }
    Ok(None)
}

/// Deletes the value of `id` on this machine; with `description`, also
/// removes and commits its workspace file.
pub fn remove(
    root: &Path,
    state: &Path,
    os: &dyn Keystore,
    id: &str,
    description: bool,
    machine: &str,
) -> Result<Option<String>, String> {
    if !is_plain_name(id) {
        return Err(format!("id `{id}` must be a plain name"));
    }
    outside_workspace(root, state)?;
    let _alone = one_at_a_time();
    let _lock = SecretsLock::acquire(state)?;
    let mut index = load_index(state)?;
    let indexed = index.secrets.iter().find(|known| known.id == id).cloned();
    let had_value = indexed.is_some();
    let described = if description {
        space::entries(root)?.into_iter().find(|entry| {
            entry.file_type == FileType::Secret
                && entry.id.as_deref() == Some(id)
                && inside(&entry.path)
        })
    } else {
        None
    };
    if !had_value && described.is_none() {
        return Err(format!("no secret `{id}` on this machine"));
    }
    if let Some(entry) = &described
        && !unlinked(root, &entry.path)
    {
        return Err(format!(
            "{}: a link on its way; Igris removes nothing through it",
            entry.path
        ));
    }
    match os.remove(id) {
        Ok(()) => {}
        // A value the system's store keeps must not be forgotten while it
        // stays there.
        Err(StoreError::Unavailable(message))
            if matches!(
                indexed,
                Some(Indexed {
                    store: Kept::Os,
                    ..
                })
            ) =>
        {
            return Err(format!(
                "the system's credential store did not open ({message}); the value of `{id}` is still there"
            ));
        }
        Err(StoreError::Unavailable(_)) => {}
        Err(StoreError::Failed(message)) => return Err(message),
    }
    FileStore::new(state)
        .remove_locked(id)
        .map_err(|error| format!("{error:?}"))?;
    index.secrets.retain(|known| known.id != id);
    save_index(state, &index)?;
    let mut commit = None;
    if let Some(entry) = described {
        fs::remove_file(root.join(&entry.path))
            .map_err(|error| format!("cannot remove {}: {error}", entry.path))?;
        space::check(root)?;
        commit = space_sync::commit_paths(
            root,
            machine,
            &[entry.path.clone(), CATALOG.to_owned()],
            &format!("igris: remove secret {id}"),
        )?;
    }
    Ok(commit)
}

/// Stores the value, in the OS store unless this machine has none, and
/// records where, without the value.
fn keep(
    state: &Path,
    os: &dyn Keystore,
    id: &str,
    value: &str,
    agreed: Read,
    public: Option<String>,
) -> Result<Kept, String> {
    let file = FileStore::new(state);
    let store = match os.set(id, value) {
        Ok(()) => {
            file.remove_locked(id)
                .map_err(|error| format!("{error:?}"))?;
            Kept::Os
        }
        Err(StoreError::Unavailable(_)) => {
            file.set_locked(id, value)
                .map_err(|error| format!("{error:?}"))?;
            Kept::File
        }
        Err(StoreError::Failed(message)) => {
            return Err(format!("the system's store refused the value: {message}"));
        }
    };
    let mut index = load_index(state)?;
    index.secrets.retain(|known| known.id != id);
    index.secrets.push(Indexed {
        id: id.to_owned(),
        store,
        scope: agreed.scope,
        env: agreed.env,
        public,
    });
    index.secrets.sort_by(|a, b| a.id.cmp(&b.id));
    save_index(state, &index)?;
    Ok(store)
}

/// The path and text of a new secret's description, next to the file of
/// its scope.
fn describe(
    entries: &[crate::domain::space::Entry],
    wanted: &Description,
) -> Result<(String, String), String> {
    let id = &wanted.id;
    let key = wanted.kind.as_deref() == Some(SSH_KEY);
    if key && wanted.env.is_some() {
        return Err(format!(
            "`{id}` is an ssh-key: it is never a variable, so it takes no --env"
        ));
    }
    let env = match wanted.env.as_deref() {
        Some(env) => env,
        None if key => "",
        None => {
            return Err(format!(
                "`{id}` is a new secret: give the variable a process receives with --env NAME"
            ));
        }
    };
    let scope = Scope::parse(wanted.scope.as_deref().unwrap_or("all"))?;
    let base = match scope.target() {
        None => {
            if entries.iter().any(|entry| entry.path.starts_with("me/")) {
                "me".to_owned()
            } else {
                String::new()
            }
        }
        Some((file_type, target)) => {
            let entry = entries
                .iter()
                .find(|entry| entry.file_type == file_type && entry.id.as_deref() == Some(target))
                .ok_or_else(|| {
                    format!(
                        "scope `{}`: no {} `{target}` in the workspace",
                        String::from(scope.clone()),
                        file_type.name()
                    )
                })?;
            entry
                .path
                .rsplit_once('/')
                .map(|(parent, _)| parent.to_owned())
                .unwrap_or_default()
        }
    };
    let path = if base.is_empty() {
        format!("secrets/{id}.toml")
    } else {
        format!("{base}/secrets/{id}.toml")
    };
    let quote = |text: &str| toml::Value::String(text.to_owned()).to_string();
    let mut text = format!(
        "# A secret's description. Its value stays on each machine (`igris secret set {id}`), never here.\ntype = \"secret\"\nschema = {SCHEMA}\nid = {}\nscope = {}\n",
        quote(id),
        quote(&String::from(scope)),
    );
    if key {
        text.push_str(&format!("kind = {}\n", quote(SSH_KEY)));
    } else {
        text.push_str(&format!("env = {}\n", quote(env)));
    }
    if let Some(description) = &wanted.description {
        text.push_str(&format!("description = {}\n", quote(description)));
    }
    Ok((path, text))
}

fn load_index(state: &Path) -> Result<Index, String> {
    let path = folder(state).join("index.toml");
    match fs::read_to_string(&path) {
        Ok(text) => toml::from_str(&text)
            .map_err(|error| format!("{}: {}", path.display(), error.message())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Index::default()),
        Err(error) => Err(format!("cannot read {}: {error}", path.display())),
    }
}

fn save_index(state: &Path, index: &Index) -> Result<(), String> {
    let text = toml::to_string(index).map_err(|error| error.to_string())?;
    write_private(&folder(state).join("index.toml"), &text)
}

/// Writes `text` to `path` through a temporary file, readable only by the
/// user on Unix.
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    let parent = path.parent().ok_or("a secrets file has no folder")?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    if !fs::symlink_metadata(parent).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(format!(
            "{} is a link: Igris keeps secrets only in a real folder",
            parent.display()
        ));
    }
    if fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.is_file()) {
        return Err(format!(
            "{} is a link: Igris does not write through it",
            path.display()
        ));
    }
    // A new file of this write alone, never one planted beforehand nor
    // one another thread of this process is writing.
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let temporary = parent.join(format!(
        ".{}.{}.{}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("secrets"),
        std::process::id(),
        WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = fs::remove_file(&temporary);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temporary)
        .map_err(|error| format!("cannot write {}: {error}", temporary.display()))?;
    std::io::Write::write_all(&mut file, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", temporary.display()))?;
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("cannot protect {}: {error}", temporary.display()))?;
    }
    fs::rename(&temporary, path)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// Whether a catalog path stays inside the workspace: relative, without
/// `..`, a root, or a drive.
fn inside(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
}

/// `path` with links resolved as far as it exists, without Windows's
/// `\\?\` prefix, so two paths compare.
fn resolved(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut existing = absolute.as_path();
    let mut rest = Vec::new();
    while fs::symlink_metadata(existing).is_err() {
        let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else {
            break;
        };
        rest.push(name.to_owned());
        existing = parent;
    }
    let mut real = fs::canonicalize(existing).unwrap_or_else(|_| existing.to_path_buf());
    if let Some(plain) = real.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        real = PathBuf::from(plain);
    }
    for name in rest.into_iter().rev() {
        real.push(name);
    }
    real
}

/// The machine's state, where the file store lives, must never be inside
/// the workspace: a value there could be committed.
fn outside_workspace(root: &Path, state: &Path) -> Result<(), String> {
    if resolved(state).starts_with(resolved(root)) {
        return Err(format!(
            "this machine's state ({}) is inside the workspace: Igris keeps secrets outside it",
            state.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::space::WorkspaceKind;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// An operating system store kept in memory, or one that is missing.
    struct Memory {
        values: RefCell<BTreeMap<String, String>>,
        available: bool,
        reads: RefCell<Vec<String>>,
    }

    impl Keystore for Memory {
        fn set(&self, id: &str, value: &str) -> Result<(), StoreError> {
            if !self.available {
                return Err(StoreError::Unavailable("no session bus".to_owned()));
            }
            self.values
                .borrow_mut()
                .insert(id.to_owned(), value.to_owned());
            Ok(())
        }
        fn get(&self, id: &str) -> Result<Option<String>, StoreError> {
            if !self.available {
                return Err(StoreError::Unavailable("no session bus".to_owned()));
            }
            self.reads.borrow_mut().push(id.to_owned());
            Ok(self.values.borrow().get(id).cloned())
        }
        fn remove(&self, id: &str) -> Result<(), StoreError> {
            if !self.available {
                return Err(StoreError::Unavailable("no session bus".to_owned()));
            }
            self.values.borrow_mut().remove(id);
            Ok(())
        }
    }

    fn memory(available: bool) -> Memory {
        Memory {
            values: RefCell::new(BTreeMap::new()),
            available,
            reads: RefCell::new(Vec::new()),
        }
    }

    struct Machine {
        dir: PathBuf,
        space: PathBuf,
        state: PathBuf,
    }

    impl Drop for Machine {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn machine(name: &str) -> Machine {
        let dir = std::env::temp_dir().join(format!("igris-secrets-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let space = dir.join("space");
        crate::application::space::init(&space, WorkspaceKind::Personal, "Doni").expect("init");
        std::fs::create_dir_all(space.join("organizations")).expect("orgs");
        std::fs::write(
            space.join("organizations/acme.toml"),
            "type = \"organization\"\nschema = 1\nid = \"acme\"\n",
        )
        .expect("org");
        for (id, owner) in [
            ("billing", "organization = \"acme\""),
            ("notes", "context = \"personal\""),
        ] {
            std::fs::write(
                space.join(format!("organizations/{id}.toml")),
                format!(
                    "type = \"project\"\nschema = 1\nid = \"{id}\"\nremote = \"https://example.com/{id}.git\"\n{owner}\n"
                ),
            )
            .expect("project");
        }
        crate::application::space::check(&space).expect("check");
        crate::application::space_sync::init_repo(&space).expect("git");
        Machine {
            state: dir.join("state"),
            dir,
            space,
        }
    }

    fn coolify() -> Description {
        Description {
            id: "acme.coolify".to_owned(),
            scope: Some("organization:acme".to_owned()),
            env: Some("COOLIFY_TOKEN".to_owned()),
            description: Some("Coolify API token".to_owned()),
            kind: None,
        }
    }

    const VALUE: &str = "c00l1fy-v4lue-n0t-a-real-one";

    #[test]
    fn a_secret_is_kept_by_the_store_and_described_without_its_value() {
        let m = machine("set");
        let os = memory(true);
        let kept = set(&m.space, &m.state, &os, &coolify(), VALUE, "laptop").expect("set");
        assert_eq!(kept.store, Kept::Os);
        let path = kept.described.expect("description written");
        assert!(path.starts_with("organizations/"), "{path}");
        let text = std::fs::read_to_string(m.space.join(&path)).expect("description");
        assert!(!text.contains(VALUE), "{text}");
        assert!(text.contains("COOLIFY_TOKEN"), "{text}");
        for file in walk(&m.state) {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            assert!(!text.contains(VALUE), "{}", file.display());
        }

        let listed = list(&m.space, &m.state, &os).expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "acme.coolify");
        assert_eq!(listed[0].env.as_deref(), Some("COOLIFY_TOKEN"));
        assert_eq!(listed[0].state, State::Present);
        assert_eq!(
            value(&m.state, &os, "acme.coolify")
                .expect("value")
                .as_deref(),
            Some(VALUE)
        );

        // Setting again replaces the value and keeps the description.
        let again = set(&m.space, &m.state, &os, &coolify(), "other", "laptop").expect("again");
        assert_eq!(again.described, None);
        assert_eq!(
            value(&m.state, &os, "acme.coolify")
                .expect("value")
                .as_deref(),
            Some("other")
        );
    }

    #[test]
    fn another_machine_lists_the_secret_as_missing() {
        let m = machine("missing");
        set(
            &m.space,
            &m.state,
            &memory(true),
            &coolify(),
            VALUE,
            "laptop",
        )
        .expect("set");
        let elsewhere = m.dir.join("other-state");
        let listed = list(&m.space, &elsewhere, &memory(true)).expect("list");
        assert_eq!(listed[0].state, State::Missing);
        assert_eq!(
            value(&elsewhere, &memory(true), "acme.coolify").expect("value"),
            None
        );
    }

    #[test]
    fn without_an_os_store_the_value_goes_to_a_file_and_says_so() {
        let m = machine("file");
        let os = memory(false);
        let kept = set(&m.space, &m.state, &os, &coolify(), VALUE, "laptop").expect("set");
        assert_eq!(kept.store, Kept::File);
        let listed = list(&m.space, &m.state, &os).expect("list");
        assert_eq!(listed[0].state, State::FileStore);
        assert_eq!(
            value(&m.state, &os, "acme.coolify")
                .expect("value")
                .as_deref(),
            Some(VALUE)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(m.state.join("secrets/values.toml"))
                .expect("file")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn removing_deletes_the_value_and_optionally_the_description() {
        let m = machine("remove");
        let os = memory(true);
        let path = set(&m.space, &m.state, &os, &coolify(), VALUE, "laptop")
            .expect("set")
            .described
            .expect("path");
        remove(&m.space, &m.state, &os, "acme.coolify", false, "laptop").expect("remove");
        assert_eq!(value(&m.state, &os, "acme.coolify").expect("value"), None);
        assert!(m.space.join(&path).is_file(), "the description stays");
        remove(&m.space, &m.state, &os, "acme.coolify", true, "laptop").expect("remove all");
        assert!(!m.space.join(&path).exists());
        assert!(list(&m.space, &m.state, &os).expect("list").is_empty());
    }

    #[test]
    fn a_new_secret_needs_a_variable_and_a_known_scope_and_a_value() {
        let m = machine("invalid");
        let os = memory(true);
        let mut no_env = coolify();
        no_env.env = None;
        assert!(set(&m.space, &m.state, &os, &no_env, VALUE, "laptop").is_err());
        let mut unknown = coolify();
        unknown.scope = Some("organization:nowhere".to_owned());
        assert!(set(&m.space, &m.state, &os, &unknown, VALUE, "laptop").is_err());
        assert!(set(&m.space, &m.state, &os, &coolify(), "", "laptop").is_err());
        let mut bad_id = coolify();
        bad_id.id = "../x".to_owned();
        assert!(set(&m.space, &m.state, &os, &bad_id, VALUE, "laptop").is_err());
        assert!(
            os.values.borrow().is_empty(),
            "nothing kept after a refusal"
        );
    }

    #[test]
    fn a_description_never_carries_the_value() {
        let m = machine("echo");
        let os = memory(true);
        let mut echoed = coolify();
        echoed.description = Some(format!("token {VALUE}"));
        assert!(set(&m.space, &m.state, &os, &echoed, VALUE, "laptop").is_err());
        assert!(os.values.borrow().is_empty());
        assert!(list(&m.space, &m.state, &os).expect("list").is_empty());
    }

    #[test]
    fn the_file_store_stays_out_of_the_workspace_and_out_of_links() {
        let m = machine("inside");
        let os = memory(false);
        let inside = m.space.join("state");
        assert!(set(&m.space, &inside, &os, &coolify(), VALUE, "laptop").is_err());
        assert!(!inside.join("secrets/values.toml").exists());

        let outside = m.dir.join("elsewhere");
        std::fs::create_dir_all(&outside).expect("outside");
        std::fs::create_dir_all(&m.state).expect("state");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&outside, m.state.join("secrets")).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(&outside, m.state.join("secrets")).is_ok();
        if linked {
            assert!(set(&m.space, &m.state, &os, &coolify(), VALUE, "laptop").is_err());
            assert!(
                std::fs::read_dir(&outside)
                    .expect("outside")
                    .next()
                    .is_none()
            );
        }
    }

    #[test]
    fn a_catalog_path_leaving_the_workspace_is_never_followed() {
        let m = machine("escape");
        let os = memory(true);
        let victim = m.dir.join("victim.toml");
        std::fs::write(
            &victim,
            "type = \"secret\"\nschema = 1\nid = \"x\"\nenv = \"X\"\n",
        )
        .expect("victim");
        let catalog = std::fs::read_to_string(m.space.join(CATALOG)).expect("catalog");
        let forged = catalog.replacen(
            "\"entries\": [",
            "\"entries\": [\n    {\"type\": \"secret\", \"id\": \"x\", \"path\": \"../victim.toml\"},",
            1,
        );
        assert_ne!(forged, catalog);
        std::fs::write(m.space.join(CATALOG), forged).expect("forge");
        let _ = remove(&m.space, &m.state, &os, "x", true, "laptop");
        assert!(victim.exists(), "a file outside the workspace was removed");
        assert!(
            list(&m.space, &m.state, &os)
                .expect("list")
                .iter()
                .all(|secret| secret.id != "x")
        );
    }

    #[test]
    fn a_value_the_store_cannot_delete_stays_indexed() {
        let m = machine("stuck");
        let os = memory(true);
        set(&m.space, &m.state, &os, &coolify(), VALUE, "laptop").expect("set");
        let stuck = Memory {
            values: RefCell::new(os.values.borrow().clone()),
            available: false,
            reads: RefCell::new(Vec::new()),
        };
        assert!(remove(&m.space, &m.state, &stuck, "acme.coolify", false, "laptop").is_err());
        assert_eq!(
            value(&m.state, &os, "acme.coolify")
                .expect("value")
                .as_deref(),
            Some(VALUE),
            "the index lost a value still in the store"
        );
    }

    fn project(id: &str, organization: &str) -> crate::domain::registry::Project {
        crate::domain::registry::Project {
            id: id.into(),
            organization: organization.into(),
            remote: "r".into(),
            revision: "main".into(),
            path: "C:/work/app".into(),
            active: true,
        }
    }

    #[test]
    fn a_project_receives_only_the_secrets_of_its_scopes() {
        let m = machine("scopes");
        let os = memory(true);
        set(&m.space, &m.state, &os, &coolify(), VALUE, "laptop").expect("acme");
        let everywhere = Description {
            id: "me.github".to_owned(),
            scope: None,
            env: Some("GITHUB_TOKEN".to_owned()),
            description: None,
            kind: None,
        };
        set(
            &m.space,
            &m.state,
            &os,
            &everywhere,
            "gh-v4lue-xyz",
            "laptop",
        )
        .expect("all");
        let personal = Description {
            id: "personal.key".to_owned(),
            scope: Some("context:personal".to_owned()),
            env: Some("PERSONAL_KEY".to_owned()),
            description: None,
            kind: None,
        };
        set(
            &m.space,
            &m.state,
            &os,
            &personal,
            "p3rs0nal-v4lue",
            "laptop",
        )
        .expect("personal");
        let missing = Description {
            id: "acme.absent".to_owned(),
            scope: Some("organization:acme".to_owned()),
            env: Some("ABSENT".to_owned()),
            description: None,
            kind: None,
        };
        set(&m.space, &m.state, &os, &missing, "gone-v4lue", "laptop").expect("absent");
        os.values.borrow_mut().remove("acme.absent");

        let names = |given: Vec<Given>| -> Vec<(String, String)> {
            given
                .into_iter()
                .map(|secret| (secret.id, secret.env))
                .collect()
        };
        let acme = for_project(&m.space, &m.state, &os, &project("billing", "acme"))
            .expect("acme")
            .given;
        assert_eq!(
            names(acme),
            [
                ("acme.coolify".to_owned(), "COOLIFY_TOKEN".to_owned()),
                ("me.github".to_owned(), "GITHUB_TOKEN".to_owned())
            ]
        );
        let gurren = for_project(&m.space, &m.state, &os, &project("site", "gurren"))
            .expect("gurren")
            .given;
        assert_eq!(
            names(gurren),
            [("me.github".to_owned(), "GITHUB_TOKEN".to_owned())]
        );
        let mine = for_project(&m.space, &m.state, &os, &project("notes", "personal"))
            .expect("mine")
            .given;
        assert_eq!(mine.len(), 2);
        assert!(mine.iter().any(|secret| secret.value == "p3rs0nal-v4lue"));
    }

    #[test]
    fn an_ssh_key_is_checked_kept_and_shown_only_by_its_public_half() {
        use crate::domain::ssh::testing::{FINGERPRINT, PUBLIC, container};
        let m = machine("ssh-key");
        let os = memory(true);
        let key = Description {
            id: "mail.ssh".to_owned(),
            scope: Some("organization:acme".to_owned()),
            env: None,
            description: Some("Stalwart mail server".to_owned()),
            kind: Some(SSH_KEY.to_owned()),
        };
        let refused = set(&m.space, &m.state, &os, &key, "n0t-a-key-at-all", "laptop")
            .expect_err("not a key");
        assert!(refused.contains("OpenSSH private key"), "{refused}");
        assert!(!m.space.join("organizations/secrets/mail.ssh.toml").exists());
        let private = container("none", 1);
        let kept = set(&m.space, &m.state, &os, &key, &private, "laptop").expect("set");
        let path = kept.described.expect("described");
        let text = std::fs::read_to_string(m.space.join(&path)).expect("description");
        assert!(
            text.contains("kind = \"ssh-key\"") && !text.contains("env"),
            "{text}"
        );
        assert!(!text.contains("OPENSSH"), "{text}");
        assert_eq!(
            public_key(&m.state, "mail.ssh").expect("index"),
            Some(PUBLIC.to_owned())
        );
        let listed = list(&m.space, &m.state, &os).expect("list");
        let entry = listed
            .iter()
            .find(|listed| listed.id == "mail.ssh")
            .expect("listed");
        assert_eq!(entry.kind.as_deref(), Some(SSH_KEY));
        assert_eq!(entry.fingerprint.as_deref(), Some(FINGERPRINT));
        let elsewhere = list(&m.space, &m.state, &memory(true)).expect("list");
        let missing = elsewhere
            .iter()
            .find(|listed| listed.id == "mail.ssh")
            .expect("listed");
        assert_eq!(
            missing.fingerprint, None,
            "no fingerprint for a key the store no longer has"
        );
        assert_eq!(
            value(&m.state, &os, "mail.ssh").expect("value").as_deref(),
            Some(private.as_str()),
            "`igris ssh` reads it"
        );
        let gift = for_project(&m.space, &m.state, &os, &project("billing", "acme")).expect("gift");
        assert!(
            gift.given.iter().all(|given| given.id != "mail.ssh"),
            "a key is never a variable"
        );
        let again = set(
            &m.space,
            &m.state,
            &os,
            &Description {
                kind: None,
                ..key.clone()
            },
            "n0t-a-key-either",
            "laptop",
        )
        .expect_err("the description says ssh-key");
        assert!(again.contains("OpenSSH private key"), "{again}");
        let error = set(
            &m.space,
            &m.state,
            &os,
            &Description {
                id: "plain.one".to_owned(),
                kind: Some("password".to_owned()),
                ..key.clone()
            },
            "s0me-v4lue",
            "laptop",
        )
        .expect_err("unknown kind");
        assert!(error.contains("ssh-key"), "{error}");
        let error = set(
            &m.space,
            &m.state,
            &os,
            &Description {
                id: "other.ssh".to_owned(),
                env: Some("MAIL_KEY".to_owned()),
                ..key.clone()
            },
            &private,
            "laptop",
        )
        .expect_err("a key is never a variable");
        assert!(error.contains("takes no --env"), "{error}");
    }

    #[test]
    fn a_kit_receives_the_secrets_it_lists_where_their_scope_covers_the_call() {
        let m = machine("kit");
        let os = memory(true);
        set(&m.space, &m.state, &os, &coolify(), VALUE, "laptop").expect("acme");
        let everywhere = Description {
            id: "me.github".to_owned(),
            scope: None,
            env: Some("GITHUB_TOKEN".to_owned()),
            description: None,
            kind: None,
        };
        set(
            &m.space,
            &m.state,
            &os,
            &everywhere,
            "gh-v4lue-xyz",
            "laptop",
        )
        .expect("all");
        let wanted = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        let billing = project("billing", "acme");
        let given = for_kit(
            &m.space,
            &m.state,
            &os,
            Some(&billing),
            &wanted(&["acme.coolify"]),
            KitOrigin::Own,
        )
        .expect("given");
        assert_eq!(
            given
                .iter()
                .map(|g| (g.id.as_str(), g.env.as_str()))
                .collect::<Vec<_>>(),
            [("acme.coolify", "COOLIFY_TOKEN")],
            "only what the kit lists"
        );
        os.reads.borrow_mut().clear();
        assert!(
            for_kit(&m.space, &m.state, &os, Some(&billing), &[], KitOrigin::Own)
                .expect("none")
                .is_empty()
        );
        assert!(
            os.reads.borrow().is_empty(),
            "a kit listing no secret reads no store"
        );
        let error = for_kit(
            &m.space,
            &m.state,
            &os,
            Some(&project("notes", "personal")),
            &wanted(&["acme.coolify"]),
            KitOrigin::Own,
        )
        .expect_err("scoped elsewhere");
        assert!(
            error.contains("acme.coolify")
                && error.contains("organization:acme")
                && error.contains("notes"),
            "{error}"
        );
        let error = for_kit(
            &m.space,
            &m.state,
            &os,
            Some(&billing),
            &wanted(&["acme.unknown"]),
            KitOrigin::Own,
        )
        .expect_err("undeclared");
        assert!(error.contains("igris secret set acme.unknown"), "{error}");
        os.values.borrow_mut().remove("acme.coolify");
        let error = for_kit(
            &m.space,
            &m.state,
            &os,
            Some(&billing),
            &wanted(&["acme.coolify"]),
            KitOrigin::Own,
        )
        .expect_err("no value here");
        assert!(
            error.contains("no value on this machine")
                && error.contains("igris secret set acme.coolify"),
            "{error}"
        );
    }

    #[test]
    fn a_kit_from_someone_else_receives_only_its_own_organization_s_secrets() {
        let m = machine("kit-shared");
        let os = memory(true);
        set(&m.space, &m.state, &os, &coolify(), VALUE, "laptop").expect("acme");
        let everywhere = Description {
            id: "me.github".to_owned(),
            scope: None,
            env: Some("GITHUB_TOKEN".to_owned()),
            description: None,
            kind: None,
        };
        set(
            &m.space,
            &m.state,
            &os,
            &everywhere,
            "gh-v4lue-xyz",
            "laptop",
        )
        .expect("all");
        let billing = project("billing", "acme");
        let call = |id: &str, origin: KitOrigin<'_>| {
            for_kit(
                &m.space,
                &m.state,
                &os,
                Some(&billing),
                &[id.to_owned()],
                origin,
            )
        };
        assert_eq!(
            call("acme.coolify", KitOrigin::Organization("acme"))
                .expect("its own")
                .len(),
            1
        );
        let error = call("me.github", KitOrigin::Organization("acme")).expect_err("all");
        assert!(
            error.contains("me.github") && error.contains("acme"),
            "{error}"
        );
        let error = call("acme.coolify", KitOrigin::Organization("other")).expect_err("other org");
        assert!(error.contains("acme.coolify"), "{error}");
        call("acme.coolify", KitOrigin::Elsewhere).expect("scoped to the place");
        let error = call("me.github", KitOrigin::Elsewhere).expect_err("never `all`");
        assert!(error.contains("me.github"), "{error}");
    }

    #[test]
    fn a_context_place_receives_its_context_s_secrets_and_no_other() {
        let m = machine("place");
        let os = memory(true);
        set(&m.space, &m.state, &os, &coolify(), VALUE, "laptop").expect("acme");
        let personal = Description {
            id: "personal.key".to_owned(),
            scope: Some("context:personal".to_owned()),
            env: Some("PERSONAL_KEY".to_owned()),
            description: None,
            kind: None,
        };
        set(
            &m.space,
            &m.state,
            &os,
            &personal,
            "p3rs0nal-v4lue",
            "laptop",
        )
        .expect("personal");
        let place = |id: &str| crate::domain::registry::Project {
            id: crate::domain::context::CONTEXT_PLACE.into(),
            ..project("unused", id)
        };
        let ids = |id: &str| -> Vec<String> {
            for_place(&m.space, &m.state, &os, Some(&place(id)))
                .expect("gift")
                .given
                .into_iter()
                .map(|secret| secret.id)
                .collect()
        };
        assert_eq!(
            ids("acme"),
            ["acme.coolify"],
            "organization:acme in acme's folder"
        );
        assert_eq!(
            ids("personal"),
            ["personal.key"],
            "context:personal in its folder"
        );
        assert!(ids("gurren").is_empty(), "nothing of the others elsewhere");
    }

    /// A machine without a system store, usable from several threads.
    struct NoStore;

    impl Keystore for NoStore {
        fn set(&self, _: &str, _: &str) -> Result<(), StoreError> {
            Err(StoreError::Unavailable("no session bus".to_owned()))
        }
        fn get(&self, _: &str) -> Result<Option<String>, StoreError> {
            Err(StoreError::Unavailable("no session bus".to_owned()))
        }
        fn remove(&self, _: &str) -> Result<(), StoreError> {
            Err(StoreError::Unavailable("no session bus".to_owned()))
        }
    }

    #[test]
    fn simultaneous_sets_in_one_process_keep_every_secret() {
        let m = machine("together");
        std::thread::scope(|scope| {
            for n in 0..6 {
                let (space, state) = (&m.space, &m.state);
                scope.spawn(move || {
                    let wanted = Description {
                        id: format!("acme.key{n}"),
                        scope: Some("organization:acme".to_owned()),
                        env: Some(format!("KEY_{n}")),
                        description: None,
                        kind: None,
                    };
                    set(
                        space,
                        state,
                        &NoStore,
                        &wanted,
                        &format!("v4lue-numb3r-{n}"),
                        "laptop",
                    )
                    .expect("set");
                });
            }
        });
        let listed = list(&m.space, &m.state, &NoStore).expect("list");
        assert_eq!(listed.len(), 6, "{listed:?}");
        for n in 0..6 {
            assert_eq!(
                value(&m.state, &NoStore, &format!("acme.key{n}")).expect("value"),
                Some(format!("v4lue-numb3r-{n}"))
            );
        }
    }

    #[test]
    fn two_separate_file_store_handles_never_lose_a_value() {
        let m = machine("handles");
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for side in 0..2 {
                let stores = [FileStore::new(&m.state), FileStore::new(&m.state)];
                let barrier = &start;
                scope.spawn(move || {
                    let file = &stores[side];
                    barrier.wait();
                    for n in 0..20 {
                        let id = format!("acme.h{n}.{side}");
                        file.set(&id, &format!("v4lue-{side}-{n}")).expect("set");
                        std::thread::yield_now();
                    }
                });
            }
        });
        let stored = FileStore::new(&m.state).load().expect("load");
        assert_eq!(stored.values.len(), 40, "lost a value in values.toml");
        for side in 0..2 {
            for n in 0..20 {
                let id = format!("acme.h{n}.{side}");
                assert_eq!(
                    FileStore::new(&m.state).get(&id).expect("get").as_deref(),
                    Some(format!("v4lue-{side}-{n}").as_str())
                );
            }
        }
    }

    #[test]
    fn a_held_lock_fails_with_a_message_instead_of_hanging() {
        let m = machine("locked");
        let _held = SecretsLock::acquire(&m.state).expect("lock");
        let started = std::time::Instant::now();
        let error = SecretsLock::acquire_for(&m.state, Duration::from_millis(200))
            .expect_err("a second handle cannot take it");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "waited too long: {:?}",
            started.elapsed()
        );
        assert!(error.contains("locked by another process"), "{error}");
        assert!(error.contains("0 seconds"), "{error}");
    }

    #[test]
    fn a_state_that_cannot_be_read_is_never_taken_for_an_empty_one() {
        let m = machine("unreadable");
        set(&m.space, &m.state, &NoStore, &coolify(), VALUE, "laptop").expect("set");
        let values = folder(&m.state).join("values.toml");
        let kept = std::fs::read_to_string(&values).expect("values");
        // A folder in its place reads as an error, not as nothing.
        std::fs::remove_file(&values).expect("remove");
        std::fs::create_dir(&values).expect("dir");
        let mut other = coolify();
        other.id = "acme.other".to_owned();
        assert!(
            set(
                &m.space,
                &m.state,
                &NoStore,
                &other,
                "an0ther-v4lue",
                "laptop"
            )
            .is_err()
        );
        std::fs::remove_dir(&values).expect("rmdir");
        std::fs::write(&values, &kept).expect("restore");
        let index = folder(&m.state).join("index.toml");
        let indexed = std::fs::read_to_string(&index).expect("index");
        std::fs::remove_file(&index).expect("remove");
        std::fs::create_dir(&index).expect("dir");
        assert!(list(&m.space, &m.state, &NoStore).is_err());
        std::fs::remove_dir(&index).expect("rmdir");
        std::fs::write(&index, indexed).expect("restore");
    }

    #[test]
    fn the_value_never_lands_in_an_id_a_scope_a_variable_or_an_encoded_description() {
        let m = machine("smuggled");
        let os = memory(true);
        let value = "plainname-v4lue-42";
        let mut as_id = coolify();
        as_id.id = value.to_owned();
        let mut as_env = coolify();
        as_env.env = Some("TOKEN_plainname_v4lue".to_owned());
        let env_value = "TOKEN_plainname_v4lue";
        let mut encoded = coolify();
        encoded.description = Some(format!(
            "token {}",
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, value)
        ));
        let mut padded = coolify();
        padded.description = Some(format!("token {value}"));
        for (wanted, secret) in [
            (&as_id, value),
            (&as_env, env_value),
            (&encoded, value),
            (&padded, value),
        ] {
            let refused = set(&m.space, &m.state, &os, wanted, secret, "laptop");
            assert!(
                refused.as_ref().is_err_and(|error| !error.contains(secret)),
                "{refused:?}"
            );
        }
        assert!(os.values.borrow().is_empty());
    }

    fn ids(gift: Gift) -> Vec<String> {
        gift.given.into_iter().map(|secret| secret.id).collect()
    }

    #[test]
    fn a_context_and_an_organization_with_one_id_stay_apart() {
        let m = machine("owners");
        std::fs::create_dir_all(m.space.join("contexts/acme")).expect("dir");
        std::fs::write(
            m.space.join("contexts/acme/context.toml"),
            "type = \"context\"\nschema = 1\nid = \"acme\"\nkind = \"other\"\n",
        )
        .expect("context");
        std::fs::write(
            m.space.join("contexts/acme/side.toml"),
            "type = \"project\"\nschema = 1\nid = \"side\"\nremote = \"https://example.com/side.git\"\ncontext = \"acme\"\n",
        )
        .expect("project");
        crate::application::space::check(&m.space).expect("check");
        let os = memory(true);
        set(&m.space, &m.state, &os, &coolify(), VALUE, "laptop").expect("acme");
        let billing = for_project(&m.space, &m.state, &os, &project("billing", "acme")).expect("b");
        assert_eq!(ids(billing), ["acme.coolify"]);
        let side = for_project(&m.space, &m.state, &os, &project("side", "acme")).expect("side");
        assert!(
            side.given.is_empty(),
            "the context acme is not the organization acme"
        );
        let unknown = for_project(&m.space, &m.state, &os, &project("ghost", "acme")).expect("g");
        assert!(
            unknown.given.is_empty(),
            "an undescribed project has no owner"
        );
    }

    #[test]
    fn a_secret_is_given_only_under_the_scope_and_variable_it_was_set_with() {
        let m = machine("consent");
        let os = memory(true);
        set(&m.space, &m.state, &os, &coolify(), VALUE, "laptop").expect("acme");
        let file = m.space.join("organizations/secrets/acme.coolify.toml");
        let original = std::fs::read_to_string(&file).expect("read");
        std::fs::write(&file, original.replace("organization:acme", "all")).expect("widen");
        crate::application::space::check(&m.space).expect("check");
        let site = for_project(&m.space, &m.state, &os, &project("site", "gurren")).expect("site");
        assert!(site.given.is_empty(), "a widened scope gives nothing");
        assert!(
            site.notes.iter().any(|note| note.contains("acme.coolify")),
            "{:?}",
            site.notes
        );
        std::fs::write(&file, original.replace("COOLIFY_TOKEN", "OTHER_NAME")).expect("rename");
        crate::application::space::check(&m.space).expect("check");
        let billing = for_project(&m.space, &m.state, &os, &project("billing", "acme")).expect("b");
        assert!(billing.given.is_empty(), "a renamed variable gives nothing");
        // Setting it again agrees to what the description says now.
        set(&m.space, &m.state, &os, &coolify(), VALUE, "laptop").expect("again");
        let billing = for_project(&m.space, &m.state, &os, &project("billing", "acme")).expect("b");
        assert_eq!(billing.given[0].env, "OTHER_NAME");
    }

    #[test]
    fn a_variable_igris_or_the_loader_relies_on_is_refused() {
        let m = machine("reserved");
        let os = memory(true);
        for name in [
            "IGRIS_PROJECT",
            "PATH",
            "LD_PRELOAD",
            "DYLD_INSERT_LIBRARIES",
            "https_proxy",
            "NODE_OPTIONS",
        ] {
            let mut wanted = coolify();
            wanted.env = Some(name.to_owned());
            assert!(
                set(&m.space, &m.state, &os, &wanted, VALUE, "laptop").is_err(),
                "{name}"
            );
        }
        assert!(os.values.borrow().is_empty());
    }

    #[test]
    fn a_value_too_short_to_hide_is_refused() {
        let m = machine("short");
        let os = memory(true);
        let refused = set(&m.space, &m.state, &os, &coolify(), "abc", "laptop");
        assert!(refused.is_err_and(|error| error.contains("4 bytes")));
    }

    #[test]
    fn a_task_reads_only_the_values_of_its_scopes_once() {
        let m = machine("reads");
        let os = memory(true);
        set(&m.space, &m.state, &os, &coolify(), VALUE, "laptop").expect("acme");
        os.reads.borrow_mut().clear();
        for_project(&m.space, &m.state, &os, &project("site", "gurren")).expect("site");
        assert!(os.reads.borrow().is_empty(), "{:?}", os.reads.borrow());
        for_project(&m.space, &m.state, &os, &project("billing", "acme")).expect("b");
        assert_eq!(*os.reads.borrow(), ["acme.coolify"]);
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    found.push(path);
                }
            }
        }
        found
    }
}
