//! The command table (spec 0021): every command form, its topic, and one
//! line about it. Help, suggestions, and the usage line come from it.

/// The topics `igris help` groups commands by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Topic {
    Start,
    Workspace,
    Tasks,
    Skills,
    Secrets,
    Evolving,
    Advanced,
}

impl Topic {
    pub(crate) const ALL: [Topic; 7] = [
        Topic::Start,
        Topic::Workspace,
        Topic::Tasks,
        Topic::Skills,
        Topic::Secrets,
        Topic::Evolving,
        Topic::Advanced,
    ];

    /// The word `igris help <topic>` takes.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Topic::Start => "start",
            Topic::Workspace => "workspace",
            Topic::Tasks => "tasks",
            Topic::Skills => "skills",
            Topic::Secrets => "secrets",
            Topic::Evolving => "evolve",
            Topic::Advanced => "advanced",
        }
    }

    /// The heading `igris help` shows.
    pub(crate) fn title(self) -> &'static str {
        match self {
            Topic::Start => "Start",
            Topic::Workspace => "Workspace and projects",
            Topic::Tasks => "Tasks and nodes",
            Topic::Skills => "Skills, MCP servers, and kits",
            Topic::Secrets => "Secrets",
            Topic::Evolving => "Evolving Igris",
            Topic::Advanced => "Advanced",
        }
    }
}

/// One form of a command, as the usage line writes it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Command {
    pub form: &'static str,
    pub topic: Topic,
    /// Shown in the short `igris help`.
    pub common: bool,
    pub summary: &'static str,
}

/// Every form, in the order of the usage line.
pub(crate) const COMMANDS: &[Command] = &[
    Command {
        form: "--version",
        topic: Topic::Start,
        common: true,
        summary: "Show the version (the banner in a terminal).",
    },
    Command {
        form: "registry init [--apply] [--path PATH]",
        topic: Topic::Advanced,
        common: false,
        summary: "Create the machine registry.",
    },
    Command {
        form: "registry validate [--path PATH]",
        topic: Topic::Advanced,
        common: false,
        summary: "Check the machine registry.",
    },
    Command {
        form: "models show --harness ID [--path PATH]",
        topic: Topic::Advanced,
        common: false,
        summary: "Show the model profiles a harness may use.",
    },
    Command {
        form: "models list [--json] [--dir DIR]",
        topic: Topic::Tasks,
        common: false,
        summary: "List model profiles for tasks and which this node offers.",
    },
    Command {
        form: "context resolve [--cwd PATH] [--json] [--path PATH] [--policies DIR]",
        topic: Topic::Advanced,
        common: false,
        summary: "Print the context package an agent gets for a folder.",
    },
    Command {
        form: "setup [--harness claude-code|codex|opencode|hermes|antigravity|daemon]... [--apply] [--remove] [--slim] [--verbose] [--home DIR] [--exe PATH] [--path PATH] [--state DIR]",
        topic: Topic::Start,
        common: true,
        summary: "Connect Igris to your harnesses: preview, then --apply.",
    },
    Command {
        form: "setup --reconcile [--json] [--path PATH] [--state DIR] [--home DIR] [--exe PATH]",
        topic: Topic::Advanced,
        common: false,
        summary: "Keep connected harnesses in step with the workspace.",
    },
    Command {
        form: "setup --headless [--id NODE] [--listen HOST:PORT] [--workspace URL] [--apply] [--path REGISTRY] [--home DIR] [--exe PATH]",
        topic: Topic::Start,
        common: false,
        summary: "Set up a server node without a desktop.",
    },
    Command {
        form: "daemon run|start|stop|status [--path PATH] [--state DIR] [--policies DIR] [--port PORT]",
        topic: Topic::Advanced,
        common: false,
        summary: "Run, start, stop, or check the background daemon.",
    },
    Command {
        form: "notices [mute ID] [--path PATH] [--state DIR]",
        topic: Topic::Start,
        common: false,
        summary: "List what harnesses tell you at session start, or hide one.",
    },
    Command {
        form: "daemon log [--lines N] [--path PATH] [--state DIR]",
        topic: Topic::Advanced,
        common: false,
        summary: "Show what the daemon did lately in the background.",
    },
    Command {
        form: "memory reindex [--json] [--path PATH]",
        topic: Topic::Advanced,
        common: false,
        summary: "Rebuild the memory search index.",
    },
    Command {
        form: "memory search QUERY [--organization ORG] [--limit N] [--json] [--path PATH]",
        topic: Topic::Workspace,
        common: false,
        summary: "Search session records and documents.",
    },
    Command {
        form: "node init [--id ID] [--listen HOST:PORT]",
        topic: Topic::Tasks,
        common: false,
        summary: "Give this machine a node identity and a peer listener.",
    },
    Command {
        form: "node show",
        topic: Topic::Tasks,
        common: false,
        summary: "Show this node's identity.",
    },
    Command {
        form: "node pair [CODE] [--replace] [--address HOST:PORT]",
        topic: Topic::Tasks,
        common: true,
        summary: "Pair with another machine by exchanging codes.",
    },
    Command {
        form: "node peers",
        topic: Topic::Tasks,
        common: false,
        summary: "List paired peers and their grants.",
    },
    Command {
        form: "node grant PEER --organization ORG|all --capability NAMES|all|admin [--project IDS] [--session ID] [--expires 7d|DATE]",
        topic: Topic::Tasks,
        common: false,
        summary: "Let a peer use capabilities for an organization.",
    },
    Command {
        form: "node revoke PEER [--organization ORG] [--capability NAMES]",
        topic: Topic::Tasks,
        common: false,
        summary: "Take back what a peer may do.",
    },
    Command {
        form: "node grant|revoke PEER --organization ORG --context",
        topic: Topic::Tasks,
        common: false,
        summary: "Let a node with a tasks grant start tasks for a context.",
    },
    Command {
        form: "node grant PEER --secrets --project IDS | node revoke PEER --secrets",
        topic: Topic::Tasks,
        common: false,
        summary: "Let tasks another person's node asks for receive this node's secrets.",
    },
    Command {
        form: "node grant|revoke PEER --organization ORG [--capability NAMES] --on NODE",
        topic: Topic::Tasks,
        common: false,
        summary: "Grant or revoke on another node you administer.",
    },
    Command {
        form: "node peers|executors|audit [--on NODE]",
        topic: Topic::Tasks,
        common: false,
        summary: "Peers, executors, or the audit log of another node.",
    },
    Command {
        form: "node secrets --on NODE",
        topic: Topic::Tasks,
        common: false,
        summary: "List the secrets of another node you administer.",
    },
    Command {
        form: "node revoke PEER --session ID",
        topic: Topic::Tasks,
        common: false,
        summary: "Take back a grant given to one session.",
    },
    Command {
        form: "node pending",
        topic: Topic::Tasks,
        common: false,
        summary: "List grants waiting for a person.",
    },
    Command {
        form: "node confirm ID [--refuse]",
        topic: Topic::Tasks,
        common: false,
        summary: "Confirm or refuse a pending grant.",
    },
    Command {
        form: "node unpair PEER",
        topic: Topic::Tasks,
        common: false,
        summary: "Forget a paired peer.",
    },
    Command {
        form: "node adopt [PEER] [--name NAME]",
        topic: Topic::Tasks,
        common: false,
        summary: "List a paired peer, or this node, as one of your machines.",
    },
    Command {
        form: "node disown PEER",
        topic: Topic::Tasks,
        common: false,
        summary: "Take a node out of your machines in the workspace.",
    },
    Command {
        form: "trust SESSION --ceiling ORG:CAPS [--ceiling ...] [--until 4h]",
        topic: Topic::Tasks,
        common: false,
        summary: "Let one session grant peer access within a ceiling.",
    },
    Command {
        form: "trust list",
        topic: Topic::Tasks,
        common: false,
        summary: "List trusted sessions.",
    },
    Command {
        form: "trust off SESSION",
        topic: Topic::Tasks,
        common: false,
        summary: "End a session's trust.",
    },
    Command {
        form: "node rotate --yes [--address HOST:PORT]",
        topic: Topic::Tasks,
        common: false,
        summary: "Give this node a new key; peers pair again.",
    },
    Command {
        form: "node audit [--peer PEER] [--limit N]",
        topic: Topic::Tasks,
        common: false,
        summary: "Read the requests peers made to this node.",
    },
    Command {
        form: "task spawn --harness ID --project ID|--context ID --title TEXT [--instruction TEXT | --instruction-file FILE] [--base REF] [--protected] [--model PROFILE] [--node PEER|auto]... [--nodes A,B] [--group NAME]",
        topic: Topic::Tasks,
        common: true,
        summary: "Start a harness on a task in its own worktree.",
    },
    Command {
        form: "fleet [--group NAME] [--json] [--follow]",
        topic: Topic::Tasks,
        common: true,
        summary: "Follow the tasks of this node and its peers.",
    },
    Command {
        form: "fleet --clear HARNESS [--path PATH]",
        topic: Topic::Tasks,
        common: false,
        summary: "Forget this machine's last failure of a harness, once fixed.",
    },
    Command {
        form: "task list [--node PEER]",
        topic: Topic::Tasks,
        common: true,
        summary: "List tasks.",
    },
    Command {
        form: "task show ID [--node PEER]",
        topic: Topic::Tasks,
        common: false,
        summary: "Show one task and its log.",
    },
    Command {
        form: "task cancel ID [--confirm | --node PEER]",
        topic: Topic::Tasks,
        common: false,
        summary: "Stop a task.",
    },
    Command {
        form: "task resume ID",
        topic: Topic::Tasks,
        common: false,
        summary: "Let a stopped session go on.",
    },
    Command {
        form: "task protect ID",
        topic: Topic::Tasks,
        common: false,
        summary: "Make a task's cancel wait for a person.",
    },
    Command {
        form: "task message ID TEXT [--node PEER]",
        topic: Topic::Tasks,
        common: false,
        summary: "Send a short message to a running task.",
    },
    Command {
        form: "group notes GROUP [--organization ORG]",
        topic: Topic::Tasks,
        common: false,
        summary: "Read a task group's board.",
    },
    Command {
        form: "group note GROUP [TEXT] [--area AREA]... [--organization ORG]",
        topic: Topic::Tasks,
        common: false,
        summary: "Add a note or a claim to a group's board.",
    },
    Command {
        form: "--version --verbose",
        topic: Topic::Start,
        common: false,
        summary: "Show the version and how this install updates.",
    },
    Command {
        form: "update [--check] [--source URL] [--path PATH]",
        topic: Topic::Start,
        common: true,
        summary: "Update Igris to the latest release.",
    },
    Command {
        form: "doctor [--path PATH] [--policies DIR] [--state DIR]",
        topic: Topic::Start,
        common: true,
        summary: "Check this machine's setup and policies.",
    },
    Command {
        form: "hook pre-tool-use --harness claude-code|codex|hermes|antigravity [--path PATH] [--policies DIR]",
        topic: Topic::Advanced,
        common: false,
        summary: "Answer a harness before a tool runs (used by hooks).",
    },
    Command {
        form: "hook session-start --harness claude-code|codex|antigravity [--path PATH] [--policies DIR]",
        topic: Topic::Advanced,
        common: false,
        summary: "Give a harness its context at session start (used by hooks).",
    },
    Command {
        form: "hook observe --harness claude-code|codex|antigravity [--path PATH]",
        topic: Topic::Advanced,
        common: false,
        summary: "Record a harness's session events (used by hooks).",
    },
    Command {
        form: "policy apply --harness claude-code|opencode|codex --project ID [--apply] [--path PATH] [--policies DIR] [--state DIR]",
        topic: Topic::Advanced,
        common: false,
        summary: "Write a project's policies into a harness's configuration.",
    },
    Command {
        form: "evolve start [--name NAME] [--base REVISION] [--upstream URL]",
        topic: Topic::Evolving,
        common: false,
        summary: "Set up Igris's source to change it.",
    },
    Command {
        form: "evolve save",
        topic: Topic::Evolving,
        common: false,
        summary: "Save your changes to Igris in the workspace.",
    },
    Command {
        form: "evolve apply",
        topic: Topic::Evolving,
        common: false,
        summary: "Build and activate your changed Igris.",
    },
    Command {
        form: "evolve status [--json]",
        topic: Topic::Evolving,
        common: false,
        summary: "Show the install channel and evolution state.",
    },
    Command {
        form: "evolve channel stable|evolved",
        topic: Topic::Evolving,
        common: false,
        summary: "Follow stable releases or your evolved build.",
    },
    Command {
        form: "evolve check [--candidate PATH]",
        topic: Topic::Evolving,
        common: false,
        summary: "Build and test a candidate before activating it.",
    },
    Command {
        form: "evolve activate --candidate PATH",
        topic: Topic::Evolving,
        common: false,
        summary: "Activate a checked candidate.",
    },
    Command {
        form: "evolve confirm ID [--refuse]",
        topic: Topic::Evolving,
        common: false,
        summary: "Confirm or refuse a pending activation.",
    },
    Command {
        form: "evolve rollback",
        topic: Topic::Evolving,
        common: false,
        summary: "Go back to the previous Igris.",
    },
    Command {
        form: "evolve export --source PATH --sync-root PATH --base REVISION [--apply]",
        topic: Topic::Evolving,
        common: false,
        summary: "Export your changes as an evolution set.",
    },
    Command {
        form: "evolve prepare --source PATH --sync-root PATH --set PATH --upstream REVISION --candidate PATH [--apply] [--build]",
        topic: Topic::Evolving,
        common: false,
        summary: "Replay your changes on a new upstream release.",
    },
    Command {
        form: "evolve continue --candidate PATH [--build]",
        topic: Topic::Evolving,
        common: false,
        summary: "Continue a replay after fixing a conflict.",
    },
    Command {
        form: "evolve skip --candidate PATH",
        topic: Topic::Evolving,
        common: false,
        summary: "Skip a change that no longer applies.",
    },
    Command {
        form: "evolve abort --candidate PATH",
        topic: Topic::Evolving,
        common: false,
        summary: "Abandon a replay.",
    },
    Command {
        form: "evolve build --candidate PATH",
        topic: Topic::Evolving,
        common: false,
        summary: "Build a replayed candidate.",
    },
    Command {
        form: "mcp serve [--root PATH] [--harness NAME] [--path PATH]",
        topic: Topic::Advanced,
        common: false,
        summary: "Serve Igris's MCP tools to a harness.",
    },
    Command {
        form: "mcp add ID [--scope SCOPE] [--secret ID]... [--env NAME=VALUE]... -- COMMAND ARGS...",
        topic: Topic::Skills,
        common: true,
        summary: "Declare an MCP server that runs a command.",
    },
    Command {
        form: "mcp add ID --url URL [--header NAME=VALUE]... [--scope SCOPE]",
        topic: Topic::Skills,
        common: false,
        summary: "Declare an MCP server reached by URL.",
    },
    Command {
        form: "mcp list [--json]",
        topic: Topic::Skills,
        common: true,
        summary: "List your MCP servers.",
    },
    Command {
        form: "mcp remove ID",
        topic: Topic::Skills,
        common: false,
        summary: "Remove an MCP server.",
    },
    Command {
        form: "mcp run ID [--project ID | --context ID]",
        topic: Topic::Skills,
        common: false,
        summary: "Run an MCP server with its secrets (used by harnesses).",
    },
    Command {
        form: "kit new NAME [--runtime mise|none|docker] [--dir DIR]",
        topic: Topic::Skills,
        common: false,
        summary: "Create a kit in your workspace.",
    },
    Command {
        form: "kit list [--json] [--dir DIR]",
        topic: Topic::Skills,
        common: false,
        summary: "List the kits you can call.",
    },
    Command {
        form: "kit show NAME [--json] [--dir DIR]",
        topic: Topic::Skills,
        common: false,
        summary: "Show a kit and its functions.",
    },
    Command {
        form: "kit call NAME FUNCTION [--args JSON] [--json]",
        topic: Topic::Skills,
        common: false,
        summary: "Call a kit's function.",
    },
    Command {
        form: "kit publish NAME",
        topic: Topic::Skills,
        common: false,
        summary: "Publish a kit's current version.",
    },
    Command {
        form: "kit revoke NAME [--version V]",
        topic: Topic::Skills,
        common: false,
        summary: "Withdraw a published kit version.",
    },
    Command {
        form: "kit accept NAME",
        topic: Topic::Skills,
        common: false,
        summary: "Accept a kit version from someone else.",
    },
    Command {
        form: "kit clean [NAME]",
        topic: Topic::Skills,
        common: false,
        summary: "Remove kit environments.",
    },
    Command {
        form: "kit add URL NAME [--version V] [--as ALIAS]",
        topic: Topic::Skills,
        common: false,
        summary: "Add a kit from another person's workspace.",
    },
    Command {
        form: "kit remove NAME",
        topic: Topic::Skills,
        common: false,
        summary: "Remove an added kit.",
    },
    Command {
        form: "space start [--join URL | --owner NAME [--kind personal|organization] [--remote URL | --create github --name NAME | --local]] [--context NAME[:KIND]]... [--organization NAME]... [--projects DIR]... [--import DIR]... [--yes] [--dir DIR]",
        topic: Topic::Start,
        common: true,
        summary: "Create or join your workspace (first run).",
    },
    Command {
        form: "space init --owner NAME [--kind personal|organization] [--dir DIR] [--remote URL]",
        topic: Topic::Workspace,
        common: false,
        summary: "Create a workspace in a folder.",
    },
    Command {
        form: "space attach DIR [--remote URL]",
        topic: Topic::Workspace,
        common: false,
        summary: "Use an existing folder as the workspace.",
    },
    Command {
        form: "space show|check [--dir DIR] [--json]",
        topic: Topic::Workspace,
        common: true,
        summary: "Show or check the workspace.",
    },
    Command {
        form: "space import DIR [--label NAME]",
        topic: Topic::Workspace,
        common: false,
        summary: "Plan an import of a folder into the workspace.",
    },
    Command {
        form: "space import --apply PLAN",
        topic: Topic::Workspace,
        common: false,
        summary: "Apply an import plan.",
    },
    Command {
        form: "space import --undo LABEL",
        topic: Topic::Workspace,
        common: false,
        summary: "Undo an import.",
    },
    Command {
        form: "space add FILE [--id ID] [--note TEXT] [--location WHERE | --recipe -- COMMAND ARGS...]",
        topic: Topic::Workspace,
        common: false,
        summary: "Store a file or a reference to one.",
    },
    Command {
        form: "space resolve ID",
        topic: Topic::Workspace,
        common: false,
        summary: "Fetch a referenced file on this machine.",
    },
    Command {
        form: "project init [DIR] [--id ID] [--organization ORG] [--node ID --address HOST:PORT [--fingerprint F]] [--share]",
        topic: Topic::Workspace,
        common: false,
        summary: "Add Igris files to a repository (.igris/).",
    },
    Command {
        form: "project check [DIR]",
        topic: Topic::Workspace,
        common: false,
        summary: "Check a repository's .igris/ files.",
    },
    Command {
        form: "project clone ID [--dir DIR]",
        topic: Topic::Workspace,
        common: false,
        summary: "Clone a workspace project on this machine.",
    },
    Command {
        form: "project node accept|refuse [DIR]",
        topic: Topic::Workspace,
        common: false,
        summary: "Accept or refuse a project's node.",
    },
    Command {
        form: "org init --id ORG",
        topic: Topic::Workspace,
        common: false,
        summary: "Serve an organization from this node.",
    },
    Command {
        form: "org invite --project IDS [--share IDS] [--expires 7d] [--uses N] [--grant-expires 90d] [--address HOST:PORT]",
        topic: Topic::Workspace,
        common: false,
        summary: "Invite contributors to an organization's projects.",
    },
    Command {
        form: "org requests",
        topic: Topic::Workspace,
        common: false,
        summary: "List requests to join the organization.",
    },
    Command {
        form: "org approve NODE [--share IDS] [--grant-expires 90d]",
        topic: Topic::Workspace,
        common: false,
        summary: "Approve a request to join.",
    },
    Command {
        form: "org refuse NODE",
        topic: Topic::Workspace,
        common: false,
        summary: "Refuse a request to join.",
    },
    Command {
        form: "org revoke NODE",
        topic: Topic::Workspace,
        common: false,
        summary: "Remove a contributor's node.",
    },
    Command {
        form: "org join CODE [--project ID] [--name NAME] [--address HOST:PORT]",
        topic: Topic::Workspace,
        common: false,
        summary: "Join an organization with an invitation code.",
    },
    Command {
        form: "org request [DIR] [--name NAME] [--address HOST:PORT]",
        topic: Topic::Workspace,
        common: false,
        summary: "Ask an organization to join its project.",
    },
    Command {
        form: "org shares [DIR]",
        topic: Topic::Workspace,
        common: false,
        summary: "Show what an organization shares with you.",
    },
    Command {
        form: "org accept-mcp ID",
        topic: Topic::Workspace,
        common: false,
        summary: "Accept an MCP server an organization shares.",
    },
    Command {
        form: "space migrate [--apply]",
        topic: Topic::Workspace,
        common: false,
        summary: "Move workspace files to the current layout.",
    },
    Command {
        form: "space sync [--json]",
        topic: Topic::Workspace,
        common: true,
        summary: "Sync the workspace with its remote.",
    },
    Command {
        form: "space clone URL [--dir DIR]",
        topic: Topic::Workspace,
        common: false,
        summary: "Join a workspace on a new machine.",
    },
    Command {
        form: "space fetch PATH...",
        topic: Topic::Workspace,
        common: false,
        summary: "Fetch documents of a sparse workspace.",
    },
    Command {
        form: "space slim [--dir DIR]",
        topic: Topic::Workspace,
        common: false,
        summary: "Keep only the essential workspace files on this machine.",
    },
    Command {
        form: "space remote URL",
        topic: Topic::Workspace,
        common: false,
        summary: "Set the workspace's remote.",
    },
    Command {
        form: "extensions [--path PATH]",
        topic: Topic::Advanced,
        common: false,
        summary: "List the extensions Igris can run.",
    },
    Command {
        form: "focus [--session ID [PROJECT | --clear]] [--path PATH]",
        topic: Topic::Workspace,
        common: false,
        summary: "Show or change the project a session works on.",
    },
    Command {
        form: "secret set ID [--scope SCOPE] [--env NAME] [--description TEXT] [--stdin]",
        topic: Topic::Secrets,
        common: true,
        summary: "Give Igris a secret, kept on this machine.",
    },
    Command {
        form: "secret list [--json]",
        topic: Topic::Secrets,
        common: true,
        summary: "List this machine's secrets (never their values).",
    },
    Command {
        form: "secret remove ID [--description]",
        topic: Topic::Secrets,
        common: false,
        summary: "Remove a secret.",
    },
    Command {
        form: "secret run [--project ID | --context ID] -- COMMAND ARGS...",
        topic: Topic::Secrets,
        common: false,
        summary: "Run a program with the secrets of its scope.",
    },
    Command {
        form: "secret set ID --kind ssh-key [--scope SCOPE] [--description TEXT] [--stdin | --generate]",
        topic: Topic::Secrets,
        common: false,
        summary: "Keep an SSH private key, or make one, on this machine.",
    },
    Command {
        form: "server list [--json]",
        topic: Topic::Secrets,
        common: false,
        summary: "List the servers your workspace declares.",
    },
    Command {
        form: "server pin ID",
        topic: Topic::Secrets,
        common: false,
        summary: "Check a server's host key and pin it in the workspace.",
    },
    Command {
        form: "ssh ID [--project ID | --context ID] [-- COMMAND ARGS...]",
        topic: Topic::Secrets,
        common: false,
        summary: "Run the system's ssh to a server, with its pinned host key.",
    },
    Command {
        form: "skill add PATH [--scope SCOPE]",
        topic: Topic::Skills,
        common: true,
        summary: "Add a skill folder to your workspace.",
    },
    Command {
        form: "skill add URL [--folder DIR] [--ref REF] [--scope SCOPE]",
        topic: Topic::Skills,
        common: true,
        summary: "Add a skill from a Git repository.",
    },
    Command {
        form: "skill update NAME [--apply] [--force]",
        topic: Topic::Skills,
        common: false,
        summary: "Update a skill added from a repository.",
    },
    Command {
        form: "skill scope NAME SCOPE",
        topic: Topic::Skills,
        common: false,
        summary: "Change where a skill is installed.",
    },
    Command {
        form: "skill list [--json]",
        topic: Topic::Skills,
        common: true,
        summary: "List your skills.",
    },
    Command {
        form: "skill remove NAME",
        topic: Topic::Skills,
        common: false,
        summary: "Remove a skill.",
    },
    Command {
        form: "skill sync [--apply] [--force] [--harness NAME]... [--home DIR] [--path PATH] [--state DIR]",
        topic: Topic::Skills,
        common: false,
        summary: "Install the workspace's skills into the harnesses.",
    },
    Command {
        form: "skill sync --hide|--unhide CHECKOUT",
        topic: Topic::Skills,
        common: false,
        summary: "Hide or show installed skills in a checkout.",
    },
    Command {
        form: "idea add TITLE [--text TEXT] [--scope SCOPE]",
        topic: Topic::Workspace,
        common: false,
        summary: "Write down an idea for later.",
    },
    Command {
        form: "idea list [--all] [--json]",
        topic: Topic::Workspace,
        common: false,
        summary: "List ideas.",
    },
    Command {
        form: "idea show ID",
        topic: Topic::Workspace,
        common: false,
        summary: "Show an idea.",
    },
    Command {
        form: "idea review|ripe ID",
        topic: Topic::Workspace,
        common: false,
        summary: "Mark an idea reviewed or ripe.",
    },
    Command {
        form: "idea promote ID --to SPEC",
        topic: Topic::Workspace,
        common: false,
        summary: "Turn an idea into a spec.",
    },
    Command {
        form: "idea drop ID --reason TEXT",
        topic: Topic::Workspace,
        common: false,
        summary: "Drop an idea with a reason.",
    },
    Command {
        form: "NAME [ARGS] (runs the extension igris-NAME)",
        topic: Topic::Advanced,
        common: false,
        summary: "Run an extension igris-NAME.",
    },
];

/// The usage line: every form, as `igris` printed it before the table;
/// the CLI reference is checked against it.
#[cfg(test)]
pub(crate) fn usage() -> String {
    let forms: Vec<&str> = COMMANDS.iter().map(|command| command.form).collect();
    format!("usage: igris {}", forms.join(" | "))
}

#[cfg(test)]
mod tests;
