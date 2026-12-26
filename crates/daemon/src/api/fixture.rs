//! A running daemon over a scratch registry, for the endpoint tests.

use crate::client::request;
use crate::server::{Config, Doctor, bind, serve};
use igris::domain::registry::Project;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::thread;

pub(crate) const TOKEN: &str = "api-token";

/// A secret store in memory, so no test writes the system's.
#[derive(Default)]
pub(crate) struct Memory(std::sync::Mutex<std::collections::BTreeMap<String, String>>);

impl igris::application::secrets::Keystore for Memory {
    fn set(&self, id: &str, value: &str) -> Result<(), igris::application::secrets::StoreError> {
        self.0
            .lock()
            .expect("memory")
            .insert(id.to_owned(), value.to_owned());
        Ok(())
    }
    fn get(&self, id: &str) -> Result<Option<String>, igris::application::secrets::StoreError> {
        Ok(self.0.lock().expect("memory").get(id).cloned())
    }
    fn remove(&self, id: &str) -> Result<(), igris::application::secrets::StoreError> {
        self.0.lock().expect("memory").remove(id);
        Ok(())
    }
}

pub(crate) struct Fixture {
    pub(crate) dir: PathBuf,
    pub(crate) keystore: std::sync::Arc<Memory>,
    port: u16,
    handle: Option<thread::JoinHandle<Result<(), String>>>,
}

impl Fixture {
    /// A registry with project `app` of organization `Gurren`, one
    /// policy, and a running server.
    pub(crate) fn start(name: &str, doctor: Option<Doctor>) -> Self {
        Self::start_in(name, "state", doctor)
    }

    /// Starts a daemon whose state folder is `state_folder` under the
    /// scratch directory, instead of the default `state`.
    pub(crate) fn start_in(name: &str, state_folder: &str, doctor: Option<Doctor>) -> Self {
        let dir =
            std::env::temp_dir().join(format!("igris-daemon-api-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let checkout = dir.join("app");
        fs::create_dir_all(&checkout).expect("checkout");
        fs::create_dir_all(dir.join("policies")).expect("policies");
        let checkout_text = checkout.display().to_string().replace('\\', "/");
        let docs = dir.join("docs/0002-index");
        fs::create_dir_all(&docs).expect("docs");
        fs::write(
            docs.join("DECISION.md"),
            "# Derived index\n\nThe memory index is rebuilt from its sources.\n",
        )
        .expect("decision");
        let docs_text = dir.join("docs").display().to_string().replace('\\', "/");
        fs::write(
            dir.join("registry.toml"),
            format!(
                "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[[projects]]\nid = \"app\"\norganization = \"Gurren\"\nremote = \"r\"\nrevision = \"main\"\npath = \"{checkout_text}\"\n[[memory.docs]]\npath = \"{docs_text}\"\nscope = \"shared\"\n"
            ),
        )
        .expect("registry");
        fs::write(
            dir.join("policies/Gurren.toml"),
            "schema_version = 1\n[paths]\ndeny = [\"**/.env*\"]\n[commands]\nask = [\"git push*\"]\n",
        )
        .expect("policy");
        let (listener, address) = bind(0).expect("bind");
        let keystore = std::sync::Arc::new(Memory::default());
        let config = Config {
            registry_path: dir.join("registry.toml"),
            state_dir: dir.join(state_folder),
            policies_dir: dir.join("policies"),
            token: TOKEN.to_owned(),
            doctor,
            reindex_on_start: false,
            peers: None,
            executors: vec![],
            keystore: keystore.clone(),
        };
        let handle = thread::spawn(move || serve(listener, config));
        Fixture {
            dir,
            keystore,
            port: address.port(),
            handle: Some(handle),
        }
    }

    pub(crate) fn project(&self) -> Project {
        Project {
            id: "app".to_owned(),
            organization: "Gurren".to_owned(),
            remote: "r".to_owned(),
            revision: "main".to_owned(),
            path: self
                .dir
                .join("app")
                .display()
                .to_string()
                .replace('\\', "/"),
            active: false,
        }
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    /// The fixture's registry with a workspace that describes `app` as a
    /// project of the organization Gurren.
    pub(crate) fn with_workspace(&self) -> std::path::PathBuf {
        let space = self.dir.join("space");
        igris::application::space::init(
            &space,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("init");
        fs::create_dir_all(space.join("organizations")).expect("orgs");
        fs::write(
            space.join("organizations/Gurren.toml"),
            "type = \"organization\"\nschema = 1\nid = \"Gurren\"\n",
        )
        .expect("org");
        fs::write(
            space.join("organizations/app.toml"),
            "type = \"project\"\nschema = 1\nid = \"app\"\nremote = \"r\"\norganization = \"Gurren\"\n",
        )
        .expect("project");
        igris::application::space::check(&space).expect("check");
        igris::application::space_sync::init_repo(&space).expect("git");
        let registry = self.dir.join("registry.toml");
        let mut text = fs::read_to_string(&registry).expect("registry");
        text.push_str(&format!(
            "[workspace]\npath = \"{}\"\n",
            space.display().to_string().replace('\\', "/")
        ));
        fs::write(&registry, text).expect("registry");
        space
    }

    pub(crate) fn keystore_is_empty(&self) -> bool {
        self.keystore.0.lock().expect("memory").is_empty()
    }

    pub(crate) fn get(&self, path: &str) -> (u16, Value) {
        self.call("GET", path, None)
    }

    pub(crate) fn call(&self, method: &str, path: &str, body: Option<&str>) -> (u16, Value) {
        let (status, body) = request(self.port, method, path, Some(TOKEN), body).expect("request");
        (status, serde_json::from_str(&body).expect("json body"))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = request(self.port, "POST", "/v1/shutdown", Some(TOKEN), None);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}
