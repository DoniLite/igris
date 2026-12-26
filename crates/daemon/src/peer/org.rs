//! Organization sharing on the peer API (spec 0008 §9, W7). A node that
//! serves an organization (`igris org init`) accepts join requests from
//! nodes it does not know yet, on this endpoint only: with a valid
//! invitation the node is admitted and granted the invitation's shares;
//! without one the request waits for an admin. A peer with a `shares`
//! grant reads the shares of its project, nothing else.

use super::{Caller, PeerState, error};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use igris::adapters::clock;
use igris::application::{org, registry};
use igris::domain::peer::Peer;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;

pub(super) fn routes() -> Router<PeerState> {
    Router::new()
        .route("/peer/v1/join", post(join))
        .route("/peer/v1/shares", get(shares))
        .route("/peer/v1/kits/{name}", get(kit_files))
        .route("/peer/v1/skills/{name}", get(skill_files))
}

#[derive(Deserialize)]
struct Join {
    node: String,
    #[serde(default)]
    address: String,
    person: String,
    project: String,
    #[serde(default)]
    invitation: Option<String>,
}

async fn join(
    State(state): State<PeerState>,
    Extension(Caller(fingerprint)): Extension<Caller>,
    body: Result<Json<Join>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(body)) = body else {
        return error(
            StatusCode::BAD_REQUEST,
            "a join request is JSON: node, person, project, and an optional invitation",
        );
    };
    let answer = tokio::task::spawn_blocking(move || {
        let dir = org_state(&state);
        let organization = org::serving(&dir)
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "this node serves no organization"))?;
        let now = clock::now();
        let request = org::JoinRequest {
            node: body.node,
            fingerprint,
            address: body.address,
            person: body.person,
            project: body.project,
            organization: organization.clone(),
            time: now.clone(),
        };
        let invitation = match &body.invitation {
            Some(token) => org::redeem(&dir, token, &request.project, &now)
                .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?,
            None => None,
        };
        match invitation {
            Some(invitation) if invitation.organization == organization => {
                org::admit(
                    &state.registry_path,
                    &request,
                    &invitation.shares,
                    invitation.grant_expires.as_deref(),
                    &now,
                )
                .map_err(|message| error(StatusCode::CONFLICT, &message))?;
                Ok::<_, Response>(
                    Json(json!({
                        "status": "joined",
                        "organization": organization,
                        "project": request.project,
                        "shares": invitation.shares,
                    }))
                    .into_response(),
                )
            }
            _ => {
                let invited = body.invitation.is_some();
                org::record_request(&dir, request)
                    .map_err(|message| error(StatusCode::BAD_REQUEST, &message))?;
                Ok((
                    StatusCode::ACCEPTED,
                    Json(json!({
                        "status": "waiting",
                        "organization": organization,
                        "note": if invited {
                            "the invitation is not valid for this project, spent, or expired; an admin can still approve the request"
                        } else {
                            "an admin of the organization approves the request"
                        },
                    })),
                )
                    .into_response())
            }
        }
    })
    .await;
    answer
        .unwrap_or_else(|_| Err(error(StatusCode::INTERNAL_SERVER_ERROR, "join failed")))
        .unwrap_or_else(|response| response)
}

async fn shares(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let answer = tokio::task::spawn_blocking(move || {
        let organization = org::serving(&org_state(&state))
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "this node serves no organization"))?;
        let project = params
            .get("project")
            .ok_or_else(|| error(StatusCode::BAD_REQUEST, "shares needs ?project=ID"))?;
        let granted = peer
            .shares(&organization, project, &clock::now())
            .ok_or_else(|| {
                error(
                    StatusCode::FORBIDDEN,
                    &format!("no shares of {organization} are granted to this node for {project}"),
                )
            })?;
        let root = registry::load(&state.registry_path)
            .ok()
            .and_then(|registry| registry.workspace)
            .map(|workspace| PathBuf::from(workspace.path))
            .ok_or_else(|| {
                error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "the organization workspace is not attached",
                )
            })?;
        let served = org::serve(&root, project, &granted)
            .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?;
        // The contributor drops its cache when the grant ends.
        let until = peer.shares_until(&organization, project, &clock::now());
        Ok::<_, Response>(
            Json(json!({ "organization": organization, "project": project, "shares": served, "until": until }))
                .into_response(),
        )
    })
    .await;
    answer
        .unwrap_or_else(|_| Err(error(StatusCode::INTERNAL_SERVER_ERROR, "shares failed")))
        .unwrap_or_else(|response| response)
}

/// The files of a kit one of the caller's granted shares offers for its
/// project (spec 0009 K6).
async fn kit_files(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    axum::extract::Path(name): axum::extract::Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let answer = tokio::task::spawn_blocking(move || {
        let organization = org::serving(&org_state(&state))
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "this node serves no organization"))?;
        let project = params
            .get("project")
            .ok_or_else(|| error(StatusCode::BAD_REQUEST, "a kit needs ?project=ID"))?;
        let granted = peer
            .shares(&organization, project, &clock::now())
            .ok_or_else(|| {
                error(
                    StatusCode::FORBIDDEN,
                    &format!("no shares of {organization} are granted to this node for {project}"),
                )
            })?;
        let root = registry::load(&state.registry_path)
            .ok()
            .and_then(|registry| registry.workspace)
            .map(|workspace| PathBuf::from(workspace.path))
            .ok_or_else(|| {
                error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "the organization workspace is not attached",
                )
            })?;
        let files = org::kit_files(&root, project, &granted, &name)
            .map_err(|message| error(StatusCode::NOT_FOUND, &message))?;
        Ok::<_, Response>(Json(files).into_response())
    })
    .await;
    answer
        .unwrap_or_else(|_| Err(error(StatusCode::INTERNAL_SERVER_ERROR, "kit failed")))
        .unwrap_or_else(|response| response)
}

/// The files of a skill one of the caller's granted shares offers for its
/// project (spec 0029 O1).
async fn skill_files(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    axum::extract::Path(name): axum::extract::Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let answer = tokio::task::spawn_blocking(move || {
        let organization = org::serving(&org_state(&state))
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "this node serves no organization"))?;
        let project = params
            .get("project")
            .ok_or_else(|| error(StatusCode::BAD_REQUEST, "a skill needs ?project=ID"))?;
        let granted = peer
            .shares(&organization, project, &clock::now())
            .ok_or_else(|| {
                error(
                    StatusCode::FORBIDDEN,
                    &format!("no shares of {organization} are granted to this node for {project}"),
                )
            })?;
        let root = registry::load(&state.registry_path)
            .ok()
            .and_then(|registry| registry.workspace)
            .map(|workspace| PathBuf::from(workspace.path))
            .ok_or_else(|| {
                error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "the organization workspace is not attached",
                )
            })?;
        let files = org::skill_files(&root, project, &granted, &name)
            .map_err(|message| error(StatusCode::NOT_FOUND, &message))?;
        Ok::<_, Response>(Json(files).into_response())
    })
    .await;
    answer
        .unwrap_or_else(|_| Err(error(StatusCode::INTERNAL_SERVER_ERROR, "skill failed")))
        .unwrap_or_else(|response| response)
}

/// How long a contributor waits for its organization's node.
const SHARES_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// The organization context of `checkout`, for a contributor's package:
/// `None` when its `.igris/` names no organization node, or one the person
/// has not accepted (never contacted then). The node answers with the
/// shares granted to this machine; those that allow it are cached beside
/// the registry, never in a workspace, and used when the node is offline;
/// a refusal drops the cache at once.
pub fn organization_shares(
    registry_path: &std::path::Path,
    checkout: &std::path::Path,
) -> Option<igris::domain::context::OrganizationShares> {
    use igris::domain::context::OrganizationShares;
    let (organization, contact) = contact(registry_path, checkout)?;
    let unavailable = |note: String| {
        Some(OrganizationShares {
            organization: organization.clone(),
            note: Some(note),
            items: Vec::new(),
        })
    };
    let Contact {
        project,
        identity,
        peer,
        cache_dir,
    } = match contact {
        Ok(contact) => contact,
        Err(note) => return unavailable(note),
    };
    let cache = cache_dir.join(format!("{project}.json"));
    let kept = policies_file(&cache_dir, &project);
    let found = FoundProject { id: project };
    let path = format!("/peer/v1/shares?project={}", found.id);
    // The person's own skills: a shared skill of the same name is
    // installed under `<organization>-<name>` (spec 0029 O1).
    let space = registry::load(registry_path)
        .ok()
        .and_then(|registry| registry.space_root().map(std::path::Path::to_path_buf));
    let own: Vec<String> = space
        .as_deref()
        .and_then(|root| igris::application::skills::list(root).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|skill| skill.name)
        .collect();
    // The person's own model profiles come before shared ones (spec 0029
    // O2).
    let own_models: Vec<String> = space
        .as_deref()
        .and_then(|root| igris::application::task_models::list(root).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|model| model.id)
        .collect();
    let items = |shares: &[org::Served]| -> Vec<igris::domain::context::Instruction> {
        let mut items = Vec::new();
        for share in shares {
            let label = format!("{organization} share {}", share.id);
            for skill in &share.skills {
                let name = &skill.name;
                let text = if own.iter().any(|mine| mine == name) {
                    format!(
                        "Skill `{name}` is installed in this checkout's skill folders as `{organization}-{name}`: you have a skill named `{name}` of your own."
                    )
                } else {
                    format!("Skill `{name}` is installed in this checkout's skill folders.")
                };
                items.push(igris::domain::context::Instruction {
                    path: format!("skills/{name}"),
                    label: format!("{label}, skill"),
                    text,
                });
            }
            for model in &share.models {
                let id = &model.id;
                let text = if own_models.iter().any(|mine| mine == id) {
                    format!(
                        "Model profile `{id}` is not used here: your own profile `{id}` comes first."
                    )
                } else {
                    format!(
                        "Model profile `{id}` can be used for tasks in this project (`--model {id}`)."
                    )
                };
                items.push(igris::domain::context::Instruction {
                    path: format!("models/{id}.toml"),
                    label: format!("{label}, model profile"),
                    text,
                });
            }
            for item in share.rules.iter().chain(&share.documents) {
                items.push(igris::domain::context::Instruction {
                    path: item.path.clone(),
                    label: label.clone(),
                    text: item.text.clone(),
                });
            }
            for item in &share.policies {
                items.push(igris::domain::context::Instruction {
                    path: item.path.clone(),
                    label: format!("{label}, policy (applied by Igris)"),
                    text: item.text.clone(),
                });
            }
        }
        items
    };
    match super::request_within(&identity, &peer, "GET", &path, None, SHARES_TIMEOUT) {
        Ok((200, body)) => {
            let answer: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            let shares: Vec<org::Served> =
                serde_json::from_value(answer["shares"].clone()).unwrap_or_default();
            keep_policies(&kept, &shares);
            let cacheable: Vec<&org::Served> = shares.iter().filter(|share| share.cache).collect();
            if cacheable.is_empty() {
                let _ = std::fs::remove_file(&cache);
            } else if let Some(dir) = cache.parent()
                && std::fs::create_dir_all(dir).is_ok()
            {
                let saved =
                    json!({ "time": clock::now(), "until": answer["until"], "shares": cacheable });
                let _ = std::fs::write(&cache, saved.to_string());
            }
            let items = items(&shares);
            if items.is_empty() {
                return unavailable("no share of the organization covers this project".to_owned());
            }
            Some(OrganizationShares {
                organization: organization.clone(),
                note: None,
                items,
            })
        }
        Ok((403 | 404, _)) => {
            let _ = std::fs::remove_file(&cache);
            let _ = std::fs::remove_file(&kept);
            unavailable(format!(
                "its node has not granted this machine shares for `{}`; ask an admin or join with an invitation (`igris org join`)",
                found.id
            ))
        }
        Ok((status, _)) => without_policies(
            cached(
                &cache,
                &organization,
                &format!("the node answered {status}"),
                &items,
            ),
            &kept,
        ),
        Err(_) => without_policies(
            cached(
                &cache,
                &organization,
                "the node did not answer in time",
                &items,
            ),
            &kept,
        ),
    }
}

/// A policy one of an organization's shares carries for a project (spec
/// 0029 O3), as this machine keeps it for the pre-tool hook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptPolicy {
    pub share: String,
    pub path: String,
    pub text: String,
}

/// Where this machine keeps the shared policies of `project`, whether or
/// not its shares may be cached: they only ever restrict.
fn policies_file(cache_dir: &std::path::Path, project: &str) -> PathBuf {
    cache_dir.join(format!("{project}.policies.json"))
}

/// Keeps the policies of the node's answer, even none: the hook then
/// knows they were loaded.
fn keep_policies(file: &std::path::Path, shares: &[org::Served]) {
    let policies: Vec<KeptPolicy> = shares
        .iter()
        .flat_map(|share| {
            share.policies.iter().map(|item| KeptPolicy {
                share: share.id.clone(),
                path: item.path.clone(),
                text: item.text.clone(),
            })
        })
        .collect();
    if let Some(dir) = file.parent()
        && std::fs::create_dir_all(dir).is_ok()
    {
        let _ = std::fs::write(file, json!({ "policies": policies }).to_string());
    }
}

/// The package from the cache, saying so when no shared policy was ever
/// kept: the hook then applies none.
fn without_policies(
    shares: Option<igris::domain::context::OrganizationShares>,
    kept: &std::path::Path,
) -> Option<igris::domain::context::OrganizationShares> {
    let mut shares = shares?;
    if !kept.exists() {
        let warning = format!(
            "{}'s policies could not be loaded: Igris applies none of them until its node answers",
            shares.organization
        );
        shares.note = Some(match shares.note.take() {
            Some(note) => format!("{note}; {warning}"),
            None => warning,
        });
    }
    Some(shares)
}

/// The policies the shares of `checkout`'s organization carry for its
/// project, as this machine last kept them, with the organization; never
/// a request to the node, so the pre-tool hook stays fast. `None` when
/// none were kept, or the checkout names no accepted node.
pub fn kept_policies(
    registry_path: &std::path::Path,
    checkout: &std::path::Path,
) -> Option<(String, Vec<KeptPolicy>)> {
    let (organization, contact) = contact(registry_path, checkout)?;
    let contact = contact.ok()?;
    let text = std::fs::read_to_string(policies_file(&contact.cache_dir, &contact.project)).ok()?;
    let saved: serde_json::Value = serde_json::from_str(&text).ok()?;
    let policies = serde_json::from_value(saved["policies"].clone()).ok()?;
    Some((organization, policies))
}

/// The kept policies of `checkout`'s organization, ready for the
/// pre-tool hook, each named by its share; one that cannot be read is
/// left out.
pub fn shared_policies(
    registry_path: &std::path::Path,
    checkout: &std::path::Path,
) -> Vec<igris::application::policy::SharedPolicy> {
    let Some((organization, kept)) = kept_policies(registry_path, checkout) else {
        return Vec::new();
    };
    kept.iter()
        .filter_map(|kept| {
            Some(igris::application::policy::SharedPolicy {
                label: format!("{organization} / {} share", kept.share),
                policy: igris::application::project_files::shared_policy(checkout, &kept.text)
                    .ok()?,
            })
        })
        .collect()
}

/// The project id a checkout's `.igris/` names.
struct FoundProject {
    id: String,
}

/// How this machine reaches the organization node of a checkout.
struct Contact {
    project: String,
    identity: super::Identity,
    peer: Peer,
    /// `cache/organizations/<organization>` beside the registry.
    cache_dir: PathBuf,
}

/// The organization of `checkout` and how to reach its node: `None` when
/// its `.igris/` names no node, or one the person has not accepted (never
/// contacted then); an error says why it cannot be reached.
fn contact(
    registry_path: &std::path::Path,
    checkout: &std::path::Path,
) -> Option<(String, Result<Contact, String>)> {
    use igris::application::project_files;
    let found = project_files::read(checkout).ok().flatten()?;
    let node = found.node?;
    if !project_files::may_contact(&project_files::nodes_path(registry_path), &node) {
        return None;
    }
    let organization = found
        .organization
        .clone()
        .unwrap_or_else(|| node.id.clone());
    if !igris::domain::peer::is_plain_name(&organization) {
        return None;
    }
    let pinned = project_files::pinned(&project_files::nodes_path(registry_path), &node);
    let Some(fingerprint) = node.fingerprint.clone().or(pinned) else {
        let note = format!(
            "node `{}` has no pinned fingerprint yet: join with `igris org join`",
            node.id
        );
        return Some((organization, Err(note)));
    };
    let Ok(identity) = super::Identity::of_registry(registry_path) else {
        let note = "this machine has no node identity: run `igris node init`".to_owned();
        return Some((organization, Err(note)));
    };
    let cache_dir = registry_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("cache/organizations")
        .join(&organization);
    let contact = Contact {
        project: found.id,
        identity,
        peer: Peer {
            id: node.id.clone(),
            address: node.address.clone(),
            fingerprint,
            grants: Vec::new(),
        },
        cache_dir,
    };
    Some((organization, Ok(contact)))
}

/// The kits an organization's shares offer to a checkout's project.
#[derive(Debug, Clone)]
pub struct KitOffers {
    pub organization: String,
    pub kits: Vec<org::SharedKit>,
    /// Whether the node answered now; otherwise the offers come from the
    /// last answer kept on this machine.
    pub live: bool,
}

/// The kits the organization node of `checkout` offers its project
/// (spec 0009 K6): asked at each call, kept beside the registry for when
/// the node is offline; a refusal forgets them at once. `None` when the
/// checkout names no accepted organization node.
pub fn kit_offers(
    registry_path: &std::path::Path,
    checkout: &std::path::Path,
) -> Option<Result<KitOffers, String>> {
    Some(
        offered(
            registry_path,
            checkout,
            "kits",
            |share| share.kits,
            |kit| kit.name.clone(),
        )?
        .map(|(organization, kits, live)| KitOffers {
            organization,
            kits,
            live,
        }),
    )
}

/// The MCP servers an organization's shares offer a checkout's project.
#[derive(Debug, Clone)]
pub struct ServerOffers {
    pub organization: String,
    pub servers: Vec<org::SharedServer>,
    /// Whether the node answered now; otherwise the offers come from the
    /// last answer kept on this machine.
    pub live: bool,
}

/// The MCP servers the organization node of `checkout` offers its project
/// (spec 0029 O2), kept like [`kit_offers`]. `None` when the checkout
/// names no accepted organization node.
pub fn server_offers(
    registry_path: &std::path::Path,
    checkout: &std::path::Path,
) -> Option<Result<ServerOffers, String>> {
    Some(
        offered(
            registry_path,
            checkout,
            "servers",
            |share| share.servers,
            |server| server.id.clone(),
        )?
        .map(|(organization, servers, live)| ServerOffers {
            organization,
            servers,
            live,
        }),
    )
}

/// The model profiles an organization's shares offer a checkout's project.
#[derive(Debug, Clone)]
pub struct ModelOffers {
    pub organization: String,
    pub models: Vec<org::SharedModel>,
    pub live: bool,
}

/// The model profiles the organization node of `checkout` offers its
/// project (spec 0029 O2), kept like [`kit_offers`]. `None` when the
/// checkout names no accepted organization node.
pub fn model_offers(
    registry_path: &std::path::Path,
    checkout: &std::path::Path,
) -> Option<Result<ModelOffers, String>> {
    Some(
        offered(
            registry_path,
            checkout,
            "models",
            |share| share.models,
            |model| model.id.clone(),
        )?
        .map(|(organization, models, live)| ModelOffers {
            organization,
            models,
            live,
        }),
    )
}

/// The valid model profiles the organization of `project`'s checkout
/// shares for it; none for a context or a checkout naming no node.
pub fn shared_models(
    registry_path: &std::path::Path,
    project: &igris::domain::registry::Project,
) -> Vec<igris::domain::task_model::TaskModel> {
    if igris::application::context::is_context_place(project) {
        return Vec::new();
    }
    model_offers(registry_path, std::path::Path::new(&project.path))
        .and_then(Result::ok)
        .map(|offers| {
            offers
                .models
                .iter()
                .filter_map(|model| igris::domain::task_model::parse(&model.text).ok())
                .filter(|model| igris::domain::task_model::is_profile_id(&model.id))
                .collect()
        })
        .unwrap_or_default()
}

/// What the shares of `checkout`'s organization node offer its project,
/// picked from each share, first share first: asked at each call and
/// kept in `<project>.<kind>.json` beside the registry; a refusal forgets
/// them at once, an unreachable node leaves the last answer. Returns the
/// organization, the offers, and whether the node answered now.
type Offered<T> = Result<(String, Vec<T>, bool), String>;

fn offered<T: serde::Serialize + serde::de::DeserializeOwned>(
    registry_path: &std::path::Path,
    checkout: &std::path::Path,
    kind: &str,
    pick: impl Fn(org::Served) -> Vec<T>,
    key: impl Fn(&T) -> String,
) -> Option<Offered<T>> {
    let (organization, contact) = contact(registry_path, checkout)?;
    let contact = match contact {
        Ok(contact) => contact,
        Err(note) => return Some(Err(note)),
    };
    let file = contact
        .cache_dir
        .join(format!("{}.{kind}.json", contact.project));
    let path = format!("/peer/v1/shares?project={}", contact.project);
    match super::request_within(
        &contact.identity,
        &contact.peer,
        "GET",
        &path,
        None,
        SHARES_TIMEOUT,
    ) {
        Ok((200, body)) => {
            let answer: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            let shares: Vec<org::Served> =
                serde_json::from_value(answer["shares"].clone()).unwrap_or_default();
            let mut found: Vec<T> = Vec::new();
            for item in shares.into_iter().flat_map(&pick) {
                if !found.iter().any(|known| key(known) == key(&item)) {
                    found.push(item);
                }
            }
            if std::fs::create_dir_all(&contact.cache_dir).is_ok() {
                let _ = std::fs::write(&file, json!({ kind: found }).to_string());
            }
            Some(Ok((organization, found, true)))
        }
        Ok((403 | 404, _)) => {
            let _ = std::fs::remove_file(&file);
            Some(Ok((organization, Vec::new(), true)))
        }
        _ => {
            let found = std::fs::read_to_string(&file)
                .ok()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                .and_then(|saved| serde_json::from_value(saved[kind].clone()).ok())
                .unwrap_or_default();
            Some(Ok((organization, found, false)))
        }
    }
}

/// The files of the shared kit `name`, from the organization node of
/// `checkout`; the caller checks them against the offered digest.
pub fn shared_kit_files(
    registry_path: &std::path::Path,
    checkout: &std::path::Path,
    name: &str,
) -> Result<org::KitFiles, String> {
    let (organization, contact) = contact(registry_path, checkout)
        .ok_or("this project names no accepted organization node")?;
    let contact = contact?;
    let path = format!("/peer/v1/kits/{name}?project={}", contact.project);
    match super::request_within(
        &contact.identity,
        &contact.peer,
        "GET",
        &path,
        None,
        KIT_TIMEOUT,
    ) {
        Ok((200, body)) => serde_json::from_str(&body)
            .map_err(|error| format!("the node of {organization} sent an unreadable kit: {error}")),
        Ok((status, body)) => Err(format!(
            "the node of {organization} refused kit `{name}` ({status}): {}",
            body.chars().take(300).collect::<String>()
        )),
        Err(error) => Err(format!(
            "the node of {organization} did not send kit `{name}`: {error}"
        )),
    }
}

/// The skills an organization's shares give a checkout's project.
#[derive(Debug, Clone)]
pub struct SharedSkills {
    pub organization: String,
    /// Each skill's name and its folder in this machine's cache.
    pub skills: Vec<(String, PathBuf)>,
    /// Why some skill could not be brought up to date, if any.
    pub notes: Vec<String>,
}

/// The skills the organization node of `checkout` shares for its project
/// (spec 0029 O1), kept in `cache/organizations/<org>/skills/<project>`
/// beside the registry, never in a workspace: brought to what the node
/// offers when it answers, emptied when it refuses, and left as they are
/// when it cannot be reached. `None` when the checkout names no accepted
/// organization node.
pub fn shared_skills(
    registry_path: &std::path::Path,
    checkout: &std::path::Path,
) -> Option<Result<SharedSkills, String>> {
    let (organization, contact) = contact(registry_path, checkout)?;
    let contact = match contact {
        Ok(contact) => contact,
        Err(note) => return Some(Err(note)),
    };
    let dir = contact.cache_dir.join("skills").join(&contact.project);
    let mut notes = Vec::new();
    let path = format!("/peer/v1/shares?project={}", contact.project);
    match super::request_within(
        &contact.identity,
        &contact.peer,
        "GET",
        &path,
        None,
        SHARES_TIMEOUT,
    ) {
        Ok((200, body)) => {
            let answer: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            let shares: Vec<org::Served> =
                serde_json::from_value(answer["shares"].clone()).unwrap_or_default();
            let mut offered: Vec<org::SharedSkill> = Vec::new();
            for skill in shares.into_iter().flat_map(|share| share.skills) {
                if igris::domain::peer::is_plain_name(&skill.name)
                    && !offered.iter().any(|known| known.name == skill.name)
                {
                    offered.push(skill);
                }
            }
            if let Err(note) = std::fs::create_dir_all(&dir) {
                return Some(Err(format!("cannot create {}: {note}", dir.display())));
            }
            for skill in &offered {
                let folder = dir.join(&skill.name);
                if igris::application::skills::skill_digest(&folder) == skill.digest {
                    continue;
                }
                if let Err(note) = fetch_skill(&contact, &organization, skill, &dir) {
                    notes.push(note);
                }
            }
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !offered.iter().any(|skill| skill.name == name) {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
        Ok((403 | 404, _)) => {
            let _ = std::fs::remove_dir_all(&dir);
        }
        _ => notes.push(format!(
            "the node of {organization} did not answer: its skills stay as last received"
        )),
    }
    let mut skills: Vec<(String, PathBuf)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().into_owned(),
                entry.path(),
            )
        })
        .filter(|(name, _)| igris::domain::peer::is_plain_name(name))
        .collect();
    skills.sort();
    Some(Ok(SharedSkills {
        organization,
        skills,
        notes,
    }))
}

/// Brings the cached copy of `skill` to what the node sends, checked
/// against the digest it offered; the old copy stays when that fails.
fn fetch_skill(
    contact: &Contact,
    organization: &str,
    skill: &org::SharedSkill,
    dir: &std::path::Path,
) -> Result<(), String> {
    let name = &skill.name;
    let path = format!("/peer/v1/skills/{name}?project={}", contact.project);
    let files: org::SkillFiles = match super::request_within(
        &contact.identity,
        &contact.peer,
        "GET",
        &path,
        None,
        KIT_TIMEOUT,
    ) {
        Ok((200, body)) => serde_json::from_str(&body).map_err(|error| {
            format!("the node of {organization} sent an unreadable skill `{name}`: {error}")
        })?,
        Ok((status, _)) => {
            return Err(format!(
                "the node of {organization} refused skill `{name}` ({status})"
            ));
        }
        Err(error) => {
            return Err(format!(
                "the node of {organization} did not send skill `{name}`: {error}"
            ));
        }
    };
    keep_skill(&files, skill, dir, organization)
}

/// Keeps received skill files as `dir/<name>` when they match the digest
/// the share offered; the old copy stays otherwise.
fn keep_skill(
    files: &org::SkillFiles,
    skill: &org::SharedSkill,
    dir: &std::path::Path,
    organization: &str,
) -> Result<(), String> {
    let name = &skill.name;
    let incoming = dir.join(format!(".incoming-{name}"));
    let _ = std::fs::remove_dir_all(&incoming);
    org::write_files(&files.files, &incoming)?;
    if igris::application::skills::skill_digest(&incoming) != skill.digest {
        let _ = std::fs::remove_dir_all(&incoming);
        return Err(format!(
            "skill `{name}` from {organization} does not match what its share offers"
        ));
    }
    let folder = dir.join(name);
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::rename(&incoming, &folder)
        .map_err(|error| format!("cannot keep skill `{name}`: {error}"))
}

/// How long a contributor waits for a shared kit's files.
const KIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// The cached shares, when the node allowed caching them.
fn cached(
    cache: &std::path::Path,
    organization: &str,
    why: &str,
    items: &dyn Fn(&[org::Served]) -> Vec<igris::domain::context::Instruction>,
) -> Option<igris::domain::context::OrganizationShares> {
    let saved: Option<serde_json::Value> = std::fs::read_to_string(cache)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok());
    // A cache never outlives the grant it came with.
    let ended = saved
        .as_ref()
        .and_then(|saved| saved["until"].as_str())
        .is_some_and(|until| until <= clock::now().as_str());
    if ended {
        let _ = std::fs::remove_file(cache);
    }
    let (time, shares) = match saved.filter(|_| !ended) {
        Some(saved) => (
            saved["time"].as_str().unwrap_or("?").to_owned(),
            serde_json::from_value::<Vec<org::Served>>(saved["shares"].clone()).unwrap_or_default(),
        ),
        None => (String::new(), Vec::new()),
    };
    let items = items(&shares);
    Some(igris::domain::context::OrganizationShares {
        organization: organization.to_owned(),
        note: Some(if items.is_empty() {
            format!("{why}; nothing cached")
        } else {
            format!("{why}; from this machine's cache of {time}")
        }),
        items,
    })
}

pub(super) fn org_state(state: &PeerState) -> PathBuf {
    org::state_dir(&state.registry_path)
}

#[cfg(test)]
mod tests {
    use super::super::testing::serve_state;
    use super::super::{Identity, PeerState, request};
    use igris::application::{node, org, space};
    use igris::domain::peer::Peer;
    use igris::domain::space::WorkspaceKind;
    use serde_json::Value;
    use std::fs;
    use std::path::{Path, PathBuf};

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        fs::write(path, text).expect("write");
    }

    /// An organization node serving `acme`, with shares `engineering` (for
    /// `billing`) and `ops` (for `infra`), and an invitation `tok` for
    /// `billing`.
    fn organization(name: &str, open: bool) -> (Scratch, Identity, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("igris-org-peer-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let identity = Identity::create(&dir.join("node"), "acme-hq").expect("identity");
        let root = dir.join("acme");
        space::init(&root, WorkspaceKind::Organization, "Acme").expect("init");
        put(
            &root.join("shares/engineering.toml"),
            "type = \"share\"\nschema = 1\nid = \"engineering\"\naudience = \"contributors\"\nprojects = [\"billing\"]\ninclude = [\"AGENTS.md\"]\ncache = true\n",
        );
        put(
            &root.join("shares/ops.toml"),
            "type = \"share\"\nschema = 1\nid = \"ops\"\naudience = \"contributors\"\nprojects = [\"billing-ops\"]\ninclude = [\"AGENTS.md\"]\n",
        );
        let registry = dir.join("registry.toml");
        fs::write(
            &registry,
            format!(
                "schema_version = 1\n[machine]\nid = \"hq\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{}'\n",
                root.display()
            ),
        )
        .expect("registry");
        if open {
            let state = org::state_dir(&registry);
            org::open(&state, "acme").expect("open");
            org::invite(
                &state,
                org::Invitation {
                    id: "i1".to_owned(),
                    token_sha256: org::token_hash("tok"),
                    organization: "acme".to_owned(),
                    projects: vec!["billing".to_owned()],
                    shares: Vec::new(),
                    expires: None,
                    uses: 1,
                    grant_expires: None,
                },
            )
            .expect("invite");
        }
        (Scratch(dir), identity, registry)
    }

    fn serve(identity: &Identity, registry: &Path) -> super::super::testing::Serving {
        let state = PeerState::new(
            registry.to_path_buf(),
            "acme-hq".to_owned(),
            registry.parent().expect("dir").join("node/audit.log"),
            None,
            Vec::new(),
        );
        serve_state(identity, registry, state)
    }

    fn contributor(name: &str) -> (Scratch, Identity) {
        let dir =
            std::env::temp_dir().join(format!("igris-org-contrib-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let identity = Identity::create(&dir.join("node"), "laptop").expect("identity");
        (Scratch(dir), identity)
    }

    fn target(server: &Identity, address: &str) -> Peer {
        Peer {
            id: "acme-hq".to_owned(),
            address: address.to_owned(),
            fingerprint: server.fingerprint(),
            grants: Vec::new(),
        }
    }

    #[test]
    fn a_contributor_joins_with_an_invitation_gets_its_share_and_loses_it_when_revoked() {
        let (_org, server, registry) = organization("join", true);
        let (_me, laptop) = contributor("join");
        let (address, shutdown, handle) = serve(&server, &registry);
        let hq = target(&server, &address);

        let (status, body) = request(&laptop, &hq, "GET", "/peer/v1/health", None).expect("health");
        assert_eq!(
            status, 403,
            "an unknown node reaches only the join endpoint: {body}"
        );

        let join = r#"{"node":"laptop","person":"Doni","project":"billing","invitation":"tok"}"#;
        let (status, body) =
            request(&laptop, &hq, "POST", "/peer/v1/join", Some(join)).expect("join");
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("\"joined\""), "{body}");

        let (status, body) =
            request(&laptop, &hq, "GET", "/peer/v1/shares?project=billing", None).expect("shares");
        assert_eq!(status, 200, "{body}");
        let value: Value = serde_json::from_str(&body).expect("json");
        let ids: Vec<&str> = value["shares"]
            .as_array()
            .expect("shares")
            .iter()
            .filter_map(|share| share["id"].as_str())
            .collect();
        assert_eq!(ids, ["engineering"], "{body}");
        assert!(
            value["shares"][0]["rules"][0]["text"]
                .as_str()
                .is_some_and(|t| !t.is_empty())
        );

        let (status, _) = request(
            &laptop,
            &hq,
            "GET",
            "/peer/v1/shares?project=billing-ops",
            None,
        )
        .expect("other");
        assert_eq!(status, 403, "another project's share is not granted");

        node::revoke(&registry, "laptop", Some("acme"), &[]).expect("revoke");
        let (status, _) =
            request(&laptop, &hq, "GET", "/peer/v1/shares?project=billing", None).expect("revoked");
        assert_eq!(status, 403, "revocation applies at once");

        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn without_an_invitation_a_request_waits_and_a_closed_node_refuses_strangers() {
        let (_org, server, registry) = organization("wait", true);
        let (_me, laptop) = contributor("wait");
        let (address, shutdown, handle) = serve(&server, &registry);
        let hq = target(&server, &address);
        let join = r#"{"node":"laptop","person":"Doni","project":"billing"}"#;
        let (status, body) =
            request(&laptop, &hq, "POST", "/peer/v1/join", Some(join)).expect("join");
        assert_eq!(status, 202, "{body}");
        let waiting = org::requests(&org::state_dir(&registry)).expect("requests");
        assert_eq!(waiting.len(), 1);
        assert_eq!(
            waiting[0].fingerprint,
            laptop.fingerprint(),
            "pinned from the handshake"
        );
        let (status, _) =
            request(&laptop, &hq, "GET", "/peer/v1/shares?project=billing", None).expect("shares");
        assert_eq!(status, 403);
        shutdown.notify_one();
        handle.join().expect("join");

        let (_closed, server, registry) = organization("closed", false);
        let (address, shutdown, handle) = serve(&server, &registry);
        let result = request(
            &laptop,
            &target(&server, &address),
            "POST",
            "/peer/v1/join",
            Some(join),
        );
        assert!(result.is_err(), "refused at the handshake: {result:?}");
        shutdown.notify_one();
        handle.join().expect("join");
    }

    /// A contributor machine: a registry, its node identity, and a checkout
    /// whose `.igris/` names `acme-hq`, accepted.
    fn contributor_machine(
        name: &str,
        server: &Identity,
        address: &str,
    ) -> (Scratch, Identity, PathBuf, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("igris-org-machine-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let registry = dir.join("registry.toml");
        put(
            &registry,
            "schema_version = 1\n[machine]\nid = \"laptop\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[node]\nid = \"laptop\"\n",
        );
        let identity =
            Identity::create(&Identity::dir(&registry).expect("dir"), "laptop").expect("identity");
        let checkout = dir.join("billing");
        put(
            &checkout.join(".igris/project.toml"),
            &format!(
                "type = \"project\"\nschema = 1\nid = \"billing\"\norganization = \"acme\"\n[organization_node]\nid = \"acme-hq\"\naddress = \"{address}\"\nfingerprint = \"{}\"\n",
                server.fingerprint()
            ),
        );
        let node = igris::application::project_files::read(&checkout)
            .expect("read")
            .expect("present")
            .node
            .expect("node");
        igris::application::project_files::remember(
            &igris::application::project_files::nodes_path(&registry),
            &node,
            true,
        )
        .expect("accept");
        (Scratch(dir), identity, registry, checkout)
    }

    #[test]
    fn the_context_gets_granted_shares_caches_what_may_be_cached_and_drops_it_when_revoked() {
        let (_org, server, org_registry) = organization("fetch", true);
        let (address, shutdown, handle) = serve(&server, &org_registry);
        let (_me, laptop, registry, checkout) = contributor_machine("fetch", &server, &address);

        let before = super::organization_shares(&registry, &checkout).expect("named");
        assert!(before.items.is_empty(), "{before:?}");
        assert!(
            before
                .note
                .as_deref()
                .is_some_and(|note| note.contains("not granted")),
            "{before:?}"
        );

        let join = r#"{"node":"laptop","person":"Doni","project":"billing","invitation":"tok"}"#;
        let hq = target(&server, &address);
        assert_eq!(
            request(&laptop, &hq, "POST", "/peer/v1/join", Some(join))
                .expect("join")
                .0,
            200
        );
        let shared = super::organization_shares(&registry, &checkout).expect("named");
        assert_eq!(shared.organization, "acme");
        assert_eq!(shared.items.len(), 1, "{shared:?}");
        assert_eq!(shared.items[0].label, "acme share engineering");
        let cache = registry
            .parent()
            .expect("dir")
            .join("cache/organizations/acme/billing.json");
        assert!(cache.is_file(), "the share allows caching");

        node::revoke(&org_registry, "laptop", Some("acme"), &[]).expect("revoke");
        let revoked = super::organization_shares(&registry, &checkout).expect("named");
        assert!(revoked.items.is_empty(), "{revoked:?}");
        assert!(!cache.exists(), "a revoked share leaves no copy");
        shutdown.notify_one();
        handle.join().expect("join");
    }

    /// Publishes `version` of the kit `report` in the organization
    /// workspace, revoked when `revoked`; its digest.
    fn publish_report(root: &Path, version: &str, says: &str, revoked: bool) -> String {
        let dir = root.join("kits/report");
        let run = if cfg!(windows) {
            put(
                &dir.join("main.cmd"),
                &format!("@echo off\r\necho {says}\r\n"),
            );
            r#"["cmd", "/d", "/c", "{kit}\\main.cmd"]"#
        } else {
            put(&dir.join("main.sh"), &format!("echo {says}\n"));
            r#"["sh", "{kit}/main.sh"]"#
        };
        put(
            &dir.join("kit.toml"),
            &format!(
                "type = \"kit\"\nschema = 1\nname = \"report\"\nversion = \"{version}\"\n[runtime]\nkind = \"none\"\n[[functions]]\nname = \"run\"\nrun = {run}\n"
            ),
        );
        let digest = igris::application::kits::digest(&dir).expect("digest");
        let revoked = if revoked {
            ", \"revoked\": \"2026-12-24T00:00:00Z\""
        } else {
            ""
        };
        put(
            &root.join("kits/report.versions.json"),
            &format!(
                "{{\"versions\": [{{\"version\": \"{version}\", \"digest\": \"{digest}\", \"machine\": \"hq\", \"at\": \"2026-12-24T00:00:00Z\"{revoked}}}]}}"
            ),
        );
        digest
    }

    #[test]
    fn a_shared_kit_runs_once_accepted_asks_again_for_a_new_version_and_stops_when_revoked() {
        use igris::application::kits;
        let (org_dir, server, org_registry) = organization("kits", true);
        let root = org_dir.0.join("acme");
        put(
            &root.join("shares/engineering.toml"),
            "type = \"share\"\nschema = 1\nid = \"engineering\"\naudience = \"contributors\"\nprojects = [\"billing\"]\ninclude = [\"AGENTS.md\", \"kits/report\"]\n",
        );
        let first = publish_report(&root, "1.0.0", "first", false);
        let (address, shutdown, handle) = serve(&server, &org_registry);
        let (_me, laptop, registry, checkout) = contributor_machine("kits", &server, &address);
        let mut text = fs::read_to_string(&registry).expect("registry");
        text.push_str(&format!(
            "[[projects]]\nid = \"billing\"\norganization = \"acme\"\nremote = \"r\"\nrevision = \"main\"\npath = '{}'\n",
            checkout.display()
        ));
        fs::write(&registry, text).expect("project");
        let call = || {
            crate::kits::invoke(
                &registry,
                "report",
                "run",
                &serde_json::json!({}),
                &crate::kits::Caller {
                    cwd: &checkout,
                    chain: "",
                    source: "",
                    secrets: None,
                },
            )
        };
        let refused = call().expect_err("not granted yet");
        assert!(
            refused.contains("no kit") || refused.contains("not found"),
            "{refused}"
        );

        let join = r#"{"node":"laptop","person":"Doni","project":"billing","invitation":"tok"}"#;
        let hq = target(&server, &address);
        assert_eq!(
            request(&laptop, &hq, "POST", "/peer/v1/join", Some(join))
                .expect("join")
                .0,
            200
        );
        let waiting = call().expect_err("not accepted");
        assert!(waiting.contains("igris kit accept report"), "{waiting}");
        let accepted = kits::accepted_path(&registry);
        let source = kits::organization_source("acme");
        kits::accept(&accepted, &source, "report", &first).expect("accept");
        assert_eq!(call().expect("runs").output.trim(), "first");

        let second = publish_report(&root, "1.1.0", "second", false);
        let again = call().expect_err("a new version asks again");
        assert!(again.contains("igris kit accept report"), "{again}");
        kits::accept(&accepted, &source, "report", &second).expect("accept");
        assert_eq!(call().expect("runs").output.trim(), "second");

        publish_report(&root, "1.1.0", "second", true);
        let revoked = call().expect_err("revoked");
        assert!(revoked.contains("no longer shared"), "{revoked}");
        let copies = registry
            .parent()
            .expect("dir")
            .join("cache/kits/.shared/acme/report");
        assert!(!copies.exists(), "its copies are removed");
        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn shared_skills_follow_the_share_and_stay_when_the_node_is_away() {
        let (org_dir, server, org_registry) = organization("skills", true);
        let root = org_dir.0.join("acme");
        put(
            &root.join("skills/review/SKILL.md"),
            "---\nname: review\ndescription: Review the Acme way.\n---\n# Review\n",
        );
        put(
            &root.join("shares/engineering.toml"),
            "type = \"share\"\nschema = 1\nid = \"engineering\"\naudience = \"contributors\"\nprojects = [\"billing\"]\ninclude = [\"AGENTS.md\", \"skills/review\"]\n",
        );
        let (address, shutdown, handle) = serve(&server, &org_registry);
        let (_me, laptop, registry, checkout) = contributor_machine("skills", &server, &address);
        let skills = || {
            super::shared_skills(&registry, &checkout)
                .expect("named")
                .expect("reached")
        };
        assert!(skills().skills.is_empty(), "not granted yet");

        let join = r#"{"node":"laptop","person":"Doni","project":"billing","invitation":"tok"}"#;
        let hq = target(&server, &address);
        assert_eq!(
            request(&laptop, &hq, "POST", "/peer/v1/join", Some(join))
                .expect("join")
                .0,
            200
        );
        let shared = skills();
        assert_eq!(shared.organization, "acme");
        assert_eq!(shared.skills.len(), 1, "{shared:?}");
        let (name, folder) = &shared.skills[0];
        assert_eq!(name, "review");
        assert!(
            folder.starts_with(
                registry
                    .parent()
                    .expect("dir")
                    .join("cache/organizations/acme")
            )
        );
        assert!(
            fs::read_to_string(folder.join("SKILL.md"))
                .expect("copy")
                .contains("the Acme way")
        );

        let said = |registry: &Path| {
            super::organization_shares(registry, &checkout)
                .expect("named")
                .items
                .into_iter()
                .filter(|item| item.label == "acme share engineering, skill")
                .map(|item| item.text)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            said(&registry),
            ["Skill `review` is installed in this checkout's skill folders."]
        );
        // The person has a `review` of their own: the package says so.
        let space = registry.parent().expect("dir").join("space");
        igris::application::space::init(
            &space,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("init");
        put(
            &space.join("skills/review/SKILL.md"),
            "---\nname: review\ndescription: My own review.\n---\n# Mine\n",
        );
        let mut text = fs::read_to_string(&registry).expect("registry");
        text.push_str(&format!("[workspace]\npath = '{}'\n", space.display()));
        fs::write(&registry, text).expect("workspace");
        assert!(
            said(&registry)[0].contains("as `acme-review`"),
            "{:?}",
            said(&registry)
        );
        put(
            &root.join("skills/review/SKILL.md"),
            "---\nname: review\ndescription: Review the new Acme way.\n---\n# Review\n",
        );
        let updated = skills();
        assert!(
            fs::read_to_string(updated.skills[0].1.join("SKILL.md"))
                .expect("copy")
                .contains("new Acme way"),
            "a changed skill is brought up to date"
        );

        // Taken out of the share while it is still granted: gone too.
        let share = root.join("shares/engineering.toml");
        let text = fs::read_to_string(&share).expect("share");
        put(&share, &text.replace(", \"skills/review\"", ""));
        assert!(skills().skills.is_empty(), "no longer included");
        put(&share, &text);
        assert_eq!(skills().skills.len(), 1);

        node::revoke(&org_registry, "laptop", Some("acme"), &[]).expect("revoke");
        assert!(
            skills().skills.is_empty(),
            "a revoked share takes its skills"
        );
        assert!(!folder.exists());

        // Granted again, then the node goes away: the skills stay.
        let invitation = org::Invitation {
            id: "i2".to_owned(),
            token_sha256: org::token_hash("tok2"),
            organization: "acme".to_owned(),
            projects: vec!["billing".to_owned()],
            shares: Vec::new(),
            expires: None,
            uses: 1,
            grant_expires: None,
        };
        org::invite(&org::state_dir(&org_registry), invitation).expect("invite");
        let join = r#"{"node":"laptop","person":"Doni","project":"billing","invitation":"tok2"}"#;
        assert_eq!(
            request(&laptop, &hq, "POST", "/peer/v1/join", Some(join))
                .expect("join")
                .0,
            200
        );
        assert_eq!(skills().skills.len(), 1);
        shutdown.notify_one();
        handle.join().expect("join");
        let away = skills();
        assert_eq!(
            away.skills.len(),
            1,
            "kept while the node is away: {away:?}"
        );
        assert!(
            away.notes
                .iter()
                .any(|note| note.contains("did not answer")),
            "{away:?}"
        );
    }

    #[test]
    fn shared_servers_follow_the_share_and_stay_when_the_node_is_away() {
        let (org_dir, server, org_registry) = organization("servers", true);
        let root = org_dir.0.join("acme");
        put(
            &root.join("mcp/penpot.toml"),
            "type = \"mcp\"\nschema = 1\nid = \"penpot\"\ncommand = [\"npx\", \"penpot-mcp\"]\n",
        );
        put(
            &root.join("shares/engineering.toml"),
            "type = \"share\"\nschema = 1\nid = \"engineering\"\naudience = \"contributors\"\nprojects = [\"billing\"]\ninclude = [\"mcp/penpot.toml\"]\n",
        );
        put(
            &root.join("models/glm.toml"),
            "type = \"model\"\nschema = 1\nid = \"glm\"\n[harnesses]\nopencode = \"zai/glm-4\"\n",
        );
        put(
            &root.join("shares/design.toml"),
            "type = \"share\"\nschema = 1\nid = \"design\"\naudience = \"contributors\"\nprojects = [\"billing\"]\ninclude = [\"mcp/penpot.toml\", \"models/glm.toml\"]\n",
        );
        let (address, shutdown, handle) = serve(&server, &org_registry);
        let (_me, laptop, registry, checkout) = contributor_machine("servers", &server, &address);
        let offers = || {
            super::server_offers(&registry, &checkout)
                .expect("named")
                .expect("reached")
        };
        assert!(offers().servers.is_empty(), "not granted yet");
        let join = r#"{"node":"laptop","person":"Doni","project":"billing","invitation":"tok"}"#;
        let hq = target(&server, &address);
        assert_eq!(
            request(&laptop, &hq, "POST", "/peer/v1/join", Some(join))
                .expect("join")
                .0,
            200
        );
        let live = offers();
        assert_eq!(
            (live.organization.as_str(), live.servers.len(), live.live),
            ("acme", 1, true)
        );
        assert_eq!(live.servers[0].id, "penpot");
        let project = igris::domain::registry::Project {
            id: "billing".to_owned(),
            organization: "acme".to_owned(),
            remote: "r".to_owned(),
            revision: "main".to_owned(),
            path: checkout.display().to_string(),
            active: true,
        };
        let models = super::shared_models(&registry, &project);
        assert_eq!(models.len(), 1, "{models:?}");
        assert_eq!(models[0].harnesses["opencode"], "zai/glm-4");
        let said: Vec<String> = super::organization_shares(&registry, &checkout)
            .expect("named")
            .items
            .into_iter()
            .filter(|item| item.label.ends_with(", model profile"))
            .map(|item| item.text)
            .collect();
        assert_eq!(
            said,
            ["Model profile `glm` can be used for tasks in this project (`--model glm`)."]
        );
        // The person has a `glm` of their own: theirs comes first.
        let space = registry.parent().expect("dir").join("space");
        igris::application::space::init(
            &space,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("init");
        put(
            &space.join("models/glm.toml"),
            "type = \"model\"\nschema = 1\nid = \"glm\"\n[harnesses]\nopencode = \"mine/glm\"\n",
        );
        let text = fs::read_to_string(&registry).expect("registry");
        fs::write(
            &registry,
            format!("{text}[workspace]\npath = '{}'\n", space.display()),
        )
        .expect("workspace");
        let said: Vec<String> = super::organization_shares(&registry, &checkout)
            .expect("named")
            .items
            .into_iter()
            .filter(|item| item.label.ends_with(", model profile"))
            .map(|item| item.text)
            .collect();
        assert_eq!(
            said,
            ["Model profile `glm` is not used here: your own profile `glm` comes first."]
        );
        node::revoke(&org_registry, "laptop", Some("acme"), &[]).expect("revoke");
        assert!(
            offers().servers.is_empty(),
            "a revoked share takes its servers"
        );
        let invitation = org::Invitation {
            id: "i2".to_owned(),
            token_sha256: org::token_hash("tok2"),
            organization: "acme".to_owned(),
            projects: vec!["billing".to_owned()],
            shares: Vec::new(),
            expires: None,
            uses: 1,
            grant_expires: None,
        };
        org::invite(&org::state_dir(&org_registry), invitation).expect("invite");
        let join = r#"{"node":"laptop","person":"Doni","project":"billing","invitation":"tok2"}"#;
        assert_eq!(
            request(&laptop, &hq, "POST", "/peer/v1/join", Some(join))
                .expect("join")
                .0,
            200
        );
        assert_eq!(offers().servers.len(), 1);
        shutdown.notify_one();
        handle.join().expect("join");
        let away = offers();
        assert_eq!((away.servers.len(), away.live), (1, false), "{away:?}");
    }

    #[test]
    fn shared_policies_are_kept_for_the_hook_and_go_with_the_share() {
        let (org_dir, server, org_registry) = organization("policies", true);
        let root = org_dir.0.join("acme");
        put(
            &root.join("policies/engineering.toml"),
            "type = \"policy\"\nschema = 1\n[paths]\ndeny = [\"secrets/**\"]\n",
        );
        put(
            &root.join("shares/engineering.toml"),
            "type = \"share\"\nschema = 1\nid = \"engineering\"\naudience = \"contributors\"\nprojects = [\"billing\"]\ninclude = [\"policies/engineering.toml\"]\n",
        );
        let (address, shutdown, handle) = serve(&server, &org_registry);
        let (_me, laptop, registry, checkout) = contributor_machine("policies", &server, &address);
        let shares = || super::organization_shares(&registry, &checkout).expect("named");
        let kept = || super::kept_policies(&registry, &checkout);
        shares();
        assert!(
            kept().is_none_or(|(_, policies)| policies.is_empty()),
            "not granted yet"
        );
        let join = r#"{"node":"laptop","person":"Doni","project":"billing","invitation":"tok"}"#;
        let hq = target(&server, &address);
        assert_eq!(
            request(&laptop, &hq, "POST", "/peer/v1/join", Some(join))
                .expect("join")
                .0,
            200
        );
        let package = shares();
        assert!(
            package
                .items
                .iter()
                .any(|item| item.label == "acme share engineering, policy (applied by Igris)"),
            "{package:?}"
        );
        let (organization, policies) = kept().expect("kept");
        assert_eq!(organization, "acme");
        assert_eq!(policies.len(), 1);
        assert_eq!(
            (policies[0].share.as_str(), policies[0].path.as_str()),
            ("engineering", "policies/engineering.toml")
        );
        let ready = super::shared_policies(&registry, &checkout);
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].label, "acme / engineering share");
        let secret = checkout.join("secrets/prod.key").display().to_string();
        assert!(matches!(
            ready[0]
                .policy
                .evaluate(igris::domain::policy::Action::Read(
                    &secret.replace('\\', "/")
                )),
            igris::domain::policy::Decision::Deny(_)
        ));
        node::revoke(&org_registry, "laptop", Some("acme"), &[]).expect("revoke");
        shares();
        assert!(kept().is_none(), "a revoked share takes its policies");
        // Granted again and loaded, then the node goes away: they stay.
        let invitation = org::Invitation {
            id: "i2".to_owned(),
            token_sha256: org::token_hash("tok2"),
            organization: "acme".to_owned(),
            projects: vec!["billing".to_owned()],
            shares: Vec::new(),
            expires: None,
            uses: 1,
            grant_expires: None,
        };
        org::invite(&org::state_dir(&org_registry), invitation).expect("invite");
        let join = r#"{"node":"laptop","person":"Doni","project":"billing","invitation":"tok2"}"#;
        assert_eq!(
            request(&laptop, &hq, "POST", "/peer/v1/join", Some(join))
                .expect("join")
                .0,
            200
        );
        shares();
        shutdown.notify_one();
        handle.join().expect("join");
        let away = shares();
        assert!(
            away.note
                .as_deref()
                .is_some_and(|note| !note.contains("policies could not be loaded")),
            "{away:?}"
        );
        assert_eq!(
            kept().expect("kept").1.len(),
            1,
            "kept while the node is away"
        );
        // With nothing kept and no node, the package says so.
        let file = registry
            .parent()
            .expect("dir")
            .join("cache/organizations/acme/billing.policies.json");
        fs::remove_file(&file).expect("kept file");
        let lost = shares();
        assert!(
            lost.note
                .as_deref()
                .is_some_and(|note| note.contains("acme's policies could not be loaded")),
            "{lost:?}"
        );
        assert!(kept().is_none());
    }

    #[test]
    fn a_received_skill_that_is_not_what_was_offered_is_not_kept() {
        let dir = std::env::temp_dir().join(format!("igris-keep-skill-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        put(&dir.join("review/SKILL.md"), "old\n");
        let files = org::SkillFiles {
            skill: org::SharedSkill {
                name: "review".to_owned(),
                digest: String::new(),
            },
            files: vec![org::KitFile {
                path: "SKILL.md".to_owned(),
                data: "bmV3Cg==".to_owned(),
            }],
        };
        let offered = org::SharedSkill {
            name: "review".to_owned(),
            digest: "not-this".to_owned(),
        };
        let error = super::keep_skill(&files, &offered, &dir, "acme").expect_err("mismatch");
        assert!(error.contains("does not match"), "{error}");
        assert_eq!(
            fs::read_to_string(dir.join("review/SKILL.md")).expect("old"),
            "old\n"
        );
        assert!(!dir.join(".incoming-review").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_offline_node_falls_back_to_the_cache_it_allowed() {
        let (_org, server, org_registry) = organization("offline", true);
        let (address, shutdown, handle) = serve(&server, &org_registry);
        let (_me, laptop, registry, checkout) = contributor_machine("offline", &server, &address);
        let join = r#"{"node":"laptop","person":"Doni","project":"billing","invitation":"tok"}"#;
        let hq = target(&server, &address);
        assert_eq!(
            request(&laptop, &hq, "POST", "/peer/v1/join", Some(join))
                .expect("join")
                .0,
            200
        );
        assert_eq!(
            super::organization_shares(&registry, &checkout)
                .expect("named")
                .items
                .len(),
            1
        );
        shutdown.notify_one();
        handle.join().expect("join");
        let offline = super::organization_shares(&registry, &checkout).expect("named");
        assert_eq!(offline.items.len(), 1, "{offline:?}");
        assert!(
            offline
                .note
                .as_deref()
                .is_some_and(|note| note.contains("cache")),
            "{offline:?}"
        );

        // A cache outliving the grant it came with is never used.
        let folder = registry
            .parent()
            .expect("dir")
            .join("cache/organizations/acme");
        let cache = std::fs::read_dir(&folder)
            .expect("cache folder")
            .flatten()
            .next()
            .expect("cache file")
            .path();
        let mut saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cache).expect("cache")).expect("json");
        saved["until"] = serde_json::json!("2020-01-01T00:00:00Z");
        std::fs::write(&cache, saved.to_string()).expect("age");
        let ended = super::organization_shares(&registry, &checkout).expect("named");
        assert!(ended.items.is_empty(), "{ended:?}");
        assert!(!cache.exists(), "the stale cache stays");
    }
}
