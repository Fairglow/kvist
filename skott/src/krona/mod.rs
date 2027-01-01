//! Krona, Skott's restricted conversational workspace for the Kvist host.

mod approval;
mod bookmark;
mod commands;
mod continuity;
mod mcp;
mod native;
mod navigator;
mod presentation;
mod tabs;
mod terminal;
mod workspace_host;

use std::{
    collections::{BTreeMap, VecDeque},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crossterm::{
    event::{self, DisableBracketedPaste, EnableBracketedPaste},
    execute,
    terminal::{EnterAlternateScreen, enable_raw_mode},
};
use ratatui::{
    Terminal,
    backend::{Backend, CrosstermBackend},
};
use sav::{CancellationToken, registry::ResolvedProfile};
use serde_json::{Value, json};
use tui_textarea::TextArea;

pub use approval::{PreparedDecision, PreparedInitialization};
pub use commands::{CommandDispatch, KvistHost, TerminalCommand};
pub use workspace_host::{
    Activity, Boundary, Handoff, HandoffResult, HandoffStep, LocalDocument, NativeView,
    ResultBinding, WorkspaceHost,
};

use self::{
    approval::{ActionResult, PreparedAction},
    mcp::Project,
    navigator::{Navigator, Notice, Turn},
    presentation::{detail, inline, title},
    tabs::{Tabs, viewer},
};

type PreviewLookup = dyn Fn(&str, &str) -> io::Result<PreparedDecision> + Send + Sync;
type InitializationLookup = dyn Fn() -> io::Result<PreparedInitialization> + Send + Sync;

/// An enabled native profile that passed Krona's pre-launch readiness check.
pub struct NavigatorProfile(ResolvedProfile);

impl NavigatorProfile {
    /// Sends a fixed, tool-free probe to the selected endpoint.
    ///
    /// The caller should disclose the profile before checking it. No user or
    /// project data is sent. The probe may load the model at the provider.
    ///
    /// # Errors
    ///
    /// Returns an error if the profile is disabled or not native, the provider
    /// cannot complete the bounded check, or the operator interrupts the check.
    pub fn verify(profile: ResolvedProfile) -> io::Result<Self> {
        let mut job = Job::spawn("krona-profile-check", move |cancel| {
            navigator::check(&profile, &cancel)?;
            Ok(Self(profile))
        })?;
        loop {
            if sav::take_interrupted() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Agent check cancelled",
                ));
            }
            if let Some(result) = job.result() {
                return result;
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
}

/// How the terminal workspace finished.
pub enum Exit {
    /// Restore the caller's terminal and exit.
    Quit,
    /// Restore the terminal before the caller opens Bark at the same scope.
    Bark,
    /// Restore the terminal before the caller reopens the initialized project.
    Initialized,
    /// Internal handoff to an explicitly requested native terminal command.
    TerminalCommand,
}

/// Selects a verified agent before opening the Krona terminal workspace.
///
/// `host` supplies the caller's trusted absolute Kvist binary and optional
/// conversational dispatch capability. `project` is the canonical project directory, or `None` for
/// general guidance outside a project. `select_profile` runs with the caller's
/// terminal before the workspace is displayed. Return `Ok(None)` to cancel.
/// `prepare_decision` reads an existing, authenticated preview and binds its
/// guarded apply capability. Skott does not run it from a tool or model turn.
/// `prepare_initialization` acts the same way for a new project. It must not
/// write before the separate terminal confirmation.
/// A Bark request returns [`Exit::Bark`]; use [`run_with_bark`] to resume
/// the workspace in place instead.
///
/// # Errors
///
/// Returns an I/O error if terminal setup, the event loop, or terminal
/// restoration or initial agent selection fails. Turn errors are displayed
/// without disabling the terminal controls.
pub fn run(
    host: impl Into<KvistHost>,
    project: Option<PathBuf>,
    directory: &Path,
    select_profile: impl FnMut() -> io::Result<Option<NavigatorProfile>>,
    prepare_decision: impl Fn(&str, &str) -> io::Result<PreparedDecision> + Send + Sync + 'static,
    prepare_initialization: impl Fn() -> io::Result<PreparedInitialization> + Send + Sync + 'static,
) -> io::Result<Exit> {
    run_with_bark(
        host,
        project,
        directory,
        select_profile,
        prepare_decision,
        prepare_initialization,
        || Ok(Some(Exit::Bark)),
    )
}

/// Opens the Krona workspace with a returning, operator-only Bark handoff.
///
/// The workspace arguments have the same meaning as in [`run`]. `open_bark`
/// runs on the foreground thread after Krona releases the terminal and
/// disarms actions and inference. The embedder must return control of the
/// terminal and validate the pinned scope before returning `Ok(None)` to
/// select a fresh profile and resume the same tabs. Return `Ok(Some(exit))` to end this workspace
/// instead, for example after initializing a previously unmanaged directory.
///
/// # Errors
///
/// Returns terminal errors as in [`run`], as well as errors from `open_bark`.
pub fn run_with_bark(
    host: impl Into<KvistHost>,
    project: Option<PathBuf>,
    directory: &Path,
    mut select_profile: impl FnMut() -> io::Result<Option<NavigatorProfile>>,
    prepare_decision: impl Fn(&str, &str) -> io::Result<PreparedDecision> + Send + Sync + 'static,
    prepare_initialization: impl Fn() -> io::Result<PreparedInitialization> + Send + Sync + 'static,
    mut open_bark: impl FnMut() -> io::Result<Option<Exit>>,
) -> io::Result<Exit> {
    run_host(
        host.into(),
        project,
        directory,
        &mut select_profile,
        Arc::new(prepare_decision),
        Arc::new(prepare_initialization),
        &mut open_bark,
        None,
    )
}

/// Open Krona with shared native Bark and Skott views.
///
/// # Errors
///
/// Reports terminal setup, native host, and workspace restoration failures.
pub fn run_workspace(
    executable: PathBuf,
    project: Option<PathBuf>,
    directory: &Path,
    mut select_profile: impl FnMut() -> io::Result<Option<NavigatorProfile>>,
    prepare_decision: impl Fn(&str, &str) -> io::Result<PreparedDecision> + Send + Sync + 'static,
    prepare_initialization: impl Fn() -> io::Result<PreparedInitialization> + Send + Sync + 'static,
    native: Box<dyn WorkspaceHost>,
) -> io::Result<Exit> {
    run_host(
        executable.into(),
        project,
        directory,
        &mut select_profile,
        Arc::new(prepare_decision),
        Arc::new(prepare_initialization),
        &mut || Ok(Some(Exit::Bark)),
        Some(native),
    )
}

fn run_host(
    host: KvistHost,
    project: Option<PathBuf>,
    directory: &Path,
    select_profile: &mut dyn FnMut() -> io::Result<Option<NavigatorProfile>>,
    prepare_decision: Arc<PreviewLookup>,
    prepare_initialization: Arc<InitializationLookup>,
    open_bark: &mut dyn FnMut() -> io::Result<Option<Exit>>,
    native: Option<Box<dyn WorkspaceHost>>,
) -> io::Result<Exit> {
    sav::install_handler();
    let project = project.map(Project::pin).transpose()?;
    let Some(profile) = select_profile()? else {
        return Ok(Exit::Quit);
    };
    let mut app = Workspace::new(
        host,
        project,
        directory,
        profile,
        prepare_decision,
        prepare_initialization,
    );
    app.native = native;
    if let Some(native) = &app.native {
        match native.history() {
            Ok(history) => app.transcript.extend(history),
            Err(error) => app.message(&format!("Workspace history unavailable: {error}")),
        }
    }
    if app.root.is_some() {
        app.start_read(Read::tool("kvist.status", json!({})), 1, false);
    }
    loop {
        let result = run_terminal(&mut app);
        if app.native.is_some() {
            if matches!(result, Ok(Exit::TerminalCommand)) {
                let resumed = app
                    .native
                    .as_mut()
                    .map(|host| host.foreground())
                    .transpose();
                match resumed {
                    Ok(Some(Some(exit))) => return Ok(exit),
                    Ok(_) => continue,
                    Err(error) => {
                        app.message(&format!("Native terminal operation: {error}"));
                        continue;
                    }
                }
            }
            app.release_to_bark();
            if let Some(native) = &mut app.native {
                native.detach()?;
            }
            return result;
        }
        match result? {
            exit @ (Exit::Bark | Exit::TerminalCommand) => {
                app.release_to_bark();
                let resumed = if matches!(exit, Exit::Bark) {
                    open_bark()?
                } else {
                    app.handoff_command()
                };
                if let Some(exit) = resumed {
                    return Ok(exit);
                }
                let Some(profile) = select_profile()? else {
                    return Ok(Exit::Quit);
                };
                app.profile = profile;
                app.message(if matches!(exit, Exit::Bark) {
                    "Returned from Bark. Ask a question to start a fresh agent conversation."
                } else {
                    "Returned to Krona with a fresh agent conversation."
                });
            }
            exit => return Ok(exit),
        }
    }
}

fn run_terminal(app: &mut Workspace) -> io::Result<Exit> {
    enable_raw_mode()?;
    let mut restore = crate::tui::TerminalRestore(true);
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let mut paste = BracketedPaste::enable()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;
    let result = event_loop(&mut terminal, app);
    let restored = paste.restore().and(restore.restore());
    match result {
        Ok(exit) => restored.map(|()| exit),
        Err(error) => {
            if let Err(restore_error) = restored {
                tracing::error!(%restore_error, "could not restore terminal after Krona error");
            }
            Err(error)
        }
    }
}

struct BracketedPaste(bool);

impl BracketedPaste {
    fn enable() -> io::Result<Self> {
        let guard = Self(true);
        execute!(io::stdout(), EnableBracketedPaste)?;
        Ok(guard)
    }

    fn restore(&mut self) -> io::Result<()> {
        self.0 = false;
        execute!(io::stdout(), DisableBracketedPaste)
    }
}

impl Drop for BracketedPaste {
    fn drop(&mut self) {
        if self.0
            && let Err(error) = self.restore()
        {
            tracing::warn!(%error, "could not restore terminal paste mode");
        }
    }
}

fn event_loop(
    terminal: &mut Terminal<impl Backend<Error = io::Error>>,
    app: &mut Workspace,
) -> io::Result<Exit> {
    loop {
        app.receive();
        if let Some(exit) = app.exit.take() {
            return Ok(exit);
        }
        if sav::take_interrupted()
            && let Some(exit) = app.leave(Exit::Quit)
        {
            return Ok(exit);
        }
        terminal.draw(|frame| app.draw(frame))?;
        if event::poll(Duration::from_millis(40))? {
            let event = event::read()?;
            if let Some(exit) = app.event(event) {
                return Ok(exit);
            }
        }
    }
}

struct Job<T> {
    cancel: CancellationToken,
    handle: Option<JoinHandle<io::Result<T>>>,
}

impl<T: Send + 'static> Job<T> {
    fn spawn(
        name: &str,
        work: impl FnOnce(CancellationToken) -> io::Result<T> + Send + 'static,
    ) -> io::Result<Self> {
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let handle = thread::Builder::new()
            .name(name.into())
            .spawn(move || work(token))?;
        Ok(Self {
            cancel,
            handle: Some(handle),
        })
    }

    fn result(&mut self) -> Option<io::Result<T>> {
        if !self.handle.as_ref()?.is_finished() {
            return None;
        }
        self.handle.take().map(|handle| {
            handle
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("Krona worker terminated unexpectedly")))
        })
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(handle) = self.handle.take()
            && handle.join().is_err()
        {
            tracing::warn!("Krona worker terminated during shutdown");
        }
    }
}

#[derive(Clone)]
enum Read {
    Tool { name: &'static str, args: Value },
    Document(String),
}

impl Read {
    fn tool(name: &'static str, args: Value) -> Self {
        Self::Tool { name, args }
    }

    fn label(&self) -> String {
        match self {
            Self::Tool { name, args } => format!(
                "{}{}",
                title(name),
                ["component", "task_id", "id"]
                    .iter()
                    .filter_map(|field| args[field].as_str())
                    .map(|value| format!(" · {value}"))
                    .collect::<String>(),
            ),
            Self::Document(locator) => locator.clone(),
        }
    }

    fn load(
        &self,
        executable: &Path,
        root: &Project,
        cancel: &CancellationToken,
    ) -> io::Result<ReadResult> {
        let mut client = mcp::Connection::start(executable, root, cancel)?;
        match self {
            Self::Tool { name, args } => {
                let payload = mcp::data(client.request(
                    "tools/call",
                    json!({"name":name,"arguments":args}),
                    cancel,
                )?)?;
                Ok(ReadResult {
                    markdown: detail(name, args, &payload)?,
                    cursor: payload["next_cursor"].as_str().map(str::to_owned),
                })
            }
            Self::Document(locator) => {
                let payload = mcp::data(client.request(
                    "krona/document",
                    json!({"locator":locator}),
                    cancel,
                )?)?;
                let data = &payload["data"];
                let field = |value: &Value| {
                    value
                        .as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| io::Error::other("Incomplete document response"))
                };
                let path = field(&data["reference"]["canonical_path"])?;
                let digest = field(&data["reference"]["revision"])?;
                let text = field(&data["markdown"])?;
                let reference = data["reference"]["section_anchor"]
                    .as_str()
                    .map_or(path.clone(), |anchor| format!("{path}#{anchor}"));
                Ok(ReadResult {
                    markdown: format!(
                        "**Source:** {} · **Revision:** {}\n\n{text}",
                        inline(&reference),
                        inline(&digest)
                    ),
                    cursor: None,
                })
            }
        }
    }

    fn key(&self) -> String {
        match self {
            Self::Tool { name, args } => format!("{name}:{args}"),
            Self::Document(locator) => format!("document:{locator}"),
        }
    }
}

struct ReadResult {
    markdown: String,
    cursor: Option<String>,
}
struct Reading {
    tab: u64,
    watch: bool,
    job: Job<ReadResult>,
}
struct View {
    read: Read,
    cursor: Option<String>,
    watch: bool,
    refresh_at: Instant,
    markdown: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Thinking {
    Auto,
    Collapsed,
    Expanded,
    Hidden,
}

struct Picker {
    filter: String,
    selected: usize,
    document: bool,
}
struct Reviewing {
    tab: u64,
    arm: bool,
    job: Job<PreparedAction>,
}

struct ToolRead {
    id: u64,
    name: &'static str,
    available: bool,
    markdown: String,
}

struct Workspace {
    host: KvistHost,
    root: Option<Project>,
    directory: PathBuf,
    preview: Arc<PreviewLookup>,
    initialize: Arc<InitializationLookup>,
    tabs: Tabs,
    views: BTreeMap<u64, View>,
    picker: Option<Picker>,
    editor: TextArea<'static>,
    status: String,
    transcript: VecDeque<String>,
    follow: bool,
    change: bool,
    jump_bottom: bool,
    draft_answer: String,
    reasoning: String,
    thinking: Thinking,
    tool_reads: VecDeque<ToolRead>,
    next_tool_read: u64,
    reading: Option<Reading>,
    bookmark: Option<Job<continuity::BookmarkResult>>,
    profile: NavigatorProfile,
    navigator: Option<Navigator>,
    generation: Option<Job<Turn>>,
    allow_workspace_request: bool,
    notices: Option<Receiver<Notice>>,
    pending: Option<String>,
    reviewing: Option<Reviewing>,
    approval: Option<(u64, PreparedAction)>,
    approval_visible: bool,
    applying: Option<(u64, Job<ActionResult>)>,
    verbose_commands: bool,
    terminal_command: Option<(Vec<String>, TerminalCommand)>,
    native: Option<Box<dyn WorkspaceHost>>,
    local_documents: BTreeMap<u64, String>,
    handoff: Option<(String, String)>,
    current_request: Option<String>,
    interpreting: Option<String>,
    continuation: Option<(String, String, String)>,
    navigator_view: Option<crate::tui::app::App>,
    last_command_agent: Option<u64>,
    history_dirty: bool,
    exit: Option<Exit>,
}

impl Workspace {
    fn new(
        host: KvistHost,
        root: Option<Project>,
        directory: &Path,
        profile: NavigatorProfile,
        preview: Arc<PreviewLookup>,
        initialize: Arc<InitializationLookup>,
    ) -> Self {
        let transcript = VecDeque::from([if root.is_some() {
            "# Krona · Kvist workspace\n\nAsk about this project or ask Krona to run a Kvist operation. Press Ctrl+H for keys.\n".to_owned()
        } else {
            "# Krona · Kvist workspace\n\nNo Kvist project was found. Ask to initialize a project, preview a scaffold, or ask a general question. Nothing has been written. Press Ctrl+H for keys.\n".to_owned()
        }]);
        Self {
            host,
            root,
            directory: directory.to_owned(),
            preview,
            initialize,
            tabs: Tabs::new(""),
            views: BTreeMap::new(),
            picker: None,
            editor: Self::new_editor(),
            status: "Agent ready".into(),
            transcript,
            follow: true,
            change: true,
            jump_bottom: false,
            draft_answer: String::new(),
            reasoning: String::new(),
            thinking: Thinking::Auto,
            tool_reads: VecDeque::new(),
            next_tool_read: 1,
            reading: None,
            bookmark: None,
            profile,
            navigator: None,
            generation: None,
            allow_workspace_request: false,
            notices: None,
            pending: None,
            reviewing: None,
            approval: None,
            approval_visible: false,
            applying: None,
            verbose_commands: false,
            terminal_command: None,
            native: None,
            local_documents: BTreeMap::new(),
            handoff: None,
            current_request: None,
            interpreting: None,
            continuation: None,
            navigator_view: None,
            last_command_agent: None,
            history_dirty: false,
            exit: None,
        }
    }

    fn log(&mut self, text: String) {
        self.transcript.push_back(text);
        let mut bytes: usize = self.transcript.iter().map(String::len).sum();
        while self.transcript.len() > 1 && bytes > 128 * 1024 {
            if let Some(removed) = self.transcript.pop_front() {
                bytes -= removed.len();
            }
        }
        self.change = true;
        self.history_dirty = true;
    }

    fn message(&mut self, text: &str) {
        self.status = text
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(160)
            .collect();
        self.log(format!("**Workspace:** {}\n", inline(text)));
    }

    fn open(&mut self, key: String, label: String, initial: &str) -> Option<u64> {
        if self.tabs.contents.len() >= 32 && !self.tabs.contents.iter().any(|tab| tab.key == key) {
            self.message("Tab limit reached; close a tab before opening another");
            return None;
        }
        Some(self.tabs.open(key, label, initial, true))
    }

    fn open_read(&mut self, read: Read, watch: bool) {
        if self.root.is_none() {
            self.message("Open Krona from a Kvist project to inspect its work");
            return;
        }
        if self.reading.is_some() {
            self.message("An inspection is already in progress; wait or press Escape");
            return;
        }
        if let Some(tab) = self.open(read.key(), read.label(), "Reading Maerg state…") {
            self.views.entry(tab).or_insert_with(|| View {
                read: read.clone(),
                cursor: None,
                watch,
                refresh_at: Instant::now(),
                markdown: None,
            });
            self.start_read(read, tab, watch);
        }
    }

    fn start_read(&mut self, read: Read, tab: u64, watch: bool) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let executable = self.host.executable.clone();
        match Job::spawn("krona-reader", move |cancel| {
            read.load(&executable, &root, &cancel)
        }) {
            Ok(job) => self.reading = Some(Reading { tab, watch, job }),
            Err(error) => self.message(&format!("Unable to start Maerg inspection: {error}")),
        }
    }

    fn refresh(&mut self, next: bool) {
        if !next && let Some(locator) = self.local_documents.get(&self.tabs.focus).cloned() {
            self.open_local_document(&locator, true);
            return;
        }
        if self.reading.is_some() {
            self.message("An inspection is already in progress");
            return;
        }
        let tab = self.tabs.focus;
        let Some(view) = self.views.get(&tab) else {
            self.message("Select a detail tab to refresh or page");
            return;
        };
        let mut read = view.read.clone();
        if next {
            match (&mut read, &view.cursor) {
                (Read::Tool { args, .. }, Some(cursor)) => args["cursor"] = json!(cursor),
                _ => {
                    self.message("This tab has no next page");
                    return;
                }
            }
        }
        self.start_read(read, tab, view.watch);
    }

    fn ask(&mut self, prompt: String) {
        self.disarm();
        if prompt.len() > 4096 {
            self.message("Question exceeds 4 KiB; shorten it before resubmitting");
            return;
        }
        if self.generation.is_some() {
            if self.pending.is_none() {
                self.pending = Some(prompt);
                self.status = "One question queued · Escape clears it".into();
            } else {
                self.message(
                    "One question is already queued; submit again when the current turn finishes",
                );
            }
            return;
        }
        self.tabs.select(1);
        self.follow = true;
        self.log(format!(
            "### You\n\n{}\n",
            blad::presentation::fenced(&prompt, "text")
        ));
        let read_only = self
            .native
            .as_ref()
            .is_some_and(|host| host.activity().busy);
        let request = (!read_only).then(|| prompt.clone());
        self.start_navigator(prompt, request, None);
    }

    fn start_navigator(
        &mut self,
        prompt: String,
        request: Option<String>,
        boundary: Option<String>,
    ) {
        self.status = "Navigator working · Escape cancels this turn".into();
        let root = self.root.clone();
        let selected = self
            .native
            .as_ref()
            .map(|host| host.selected_profile(&self.profile.0.name))
            .transpose();
        let selected = match selected {
            Ok(selected) => selected,
            Err(error) => {
                self.message(&format!("Navigator unavailable: {error}"));
                return;
            }
        };
        let profile = selected.unwrap_or_else(|| self.profile.0.clone());
        let revalidate = profile != self.profile.0;
        let host = self.host.clone();
        let reactive = self.native.is_some();
        let can_handoff = reactive && request.is_some();
        let prompt = match (&self.native, &boundary) {
            (Some(host), None) => host.model_text(&prompt),
            _ => prompt,
        };
        let previous = self
            .navigator
            .take()
            .filter(|_| boundary.is_none() && !revalidate && (!reactive || can_handoff));
        self.current_request = request;
        self.interpreting = boundary;
        let (send, receive) = mpsc::channel();
        match Job::spawn("krona-navigator", move |cancel| {
            if revalidate {
                navigator::check(&profile, &cancel)?;
            }
            Navigator::invoke(
                previous,
                &profile,
                &host,
                root.as_ref(),
                prompt,
                &send,
                &cancel,
                reactive,
                can_handoff,
            )
        }) {
            Ok(job) => {
                if reactive {
                    self.show_navigator_session();
                }
                self.generation = Some(job);
                self.allow_workspace_request = true;
                self.notices = Some(receive);
            }
            Err(error) => self.message(&format!("Unable to start navigator: {error}")),
        }
    }

    fn cancel(&mut self) -> bool {
        self.pending = None;
        self.allow_workspace_request = false;
        if let Some(job) = &self.generation {
            job.cancel.cancel();
            self.status = "Cancelling navigator…".into();
            true
        } else if let Some(reading) = &self.reading {
            reading.job.cancel.cancel();
            self.status = "Cancelling inspection…".into();
            true
        } else {
            false
        }
    }

    fn release_to_bark(&mut self) {
        self.disarm();
        self.navigator = None;
        self.pending = None;
        self.notices = None;
        self.generation = None;
        self.current_request = None;
        self.draft_answer.clear();
        self.reasoning.clear();
        self.change = true;
    }

    fn review(&mut self, component: String, plan: String) {
        if self.root.is_none() {
            self.message("An existing project is required to review a decision");
            return;
        }
        let key = format!("review:{}", json!([component, plan]));
        let lookup = self.preview.clone();
        self.prepare_action(key, "Exact decision preview", move || {
            lookup(&component, &plan).map(PreparedAction::Decision)
        });
    }

    fn initialize(&mut self) {
        if self.root.is_some() {
            self.message("This window already has a project. Ask the navigator for its status.");
            return;
        }
        let lookup = self.initialize.clone();
        self.prepare_action("init".into(), "Project setup", move || {
            lookup().map(PreparedAction::Initialization)
        });
    }

    fn prepare_action(
        &mut self,
        key: String,
        title: &str,
        lookup: impl FnOnce() -> io::Result<PreparedAction> + Send + 'static,
    ) {
        if self.reviewing.is_some() || self.applying.is_some() {
            self.message("Finish or defer the current preview first");
            return;
        }
        self.disarm();
        let Some(tab) = self.open(key, title.into(), "Preparing the exact preview…") else {
            return;
        };
        match Job::spawn("krona-action-preview", move |_| lookup()) {
            Ok(job) => {
                self.reviewing = Some(Reviewing {
                    tab,
                    arm: true,
                    job,
                })
            }
            Err(error) => self.message(&format!("Unable to prepare the preview: {error}")),
        }
    }

    fn disarm(&mut self) {
        self.allow_workspace_request = false;
        let mut armed = self.approval.take().is_some();
        if let Some(reviewing) = &mut self.reviewing {
            armed |= reviewing.arm;
            reviewing.arm = false;
        }
        if armed {
            self.status = "Approval deferred • request a fresh preview to confirm".into();
        }
    }

    fn apply(&mut self) {
        if !self.approval_visible || !self.editor.lines().iter().all(String::is_empty) {
            return;
        }
        let Some((tab, action)) = self.approval.take() else {
            return;
        };
        if self.tabs.focus != tab || self.picker.is_some() || self.applying.is_some() {
            return;
        }
        let decision = matches!(action, PreparedAction::Decision(_));
        match Job::spawn("krona-action-apply", move |_| action.apply()) {
            Ok(job) => {
                self.applying = Some((tab, job));
                self.status = if decision {
                    "Applying the exact decision • awaiting Maerg receipt"
                } else {
                    "Initializing the selected directory • awaiting Maerg result"
                }
                .into();
            }
            Err(error) => self.message(&format!(
                "Action not dispatched: {error}. Reopen the preview to confirm again."
            )),
        }
    }

    fn receive(&mut self) {
        if let Some(reviewing) = &mut self.reviewing
            && let Some(result) = reviewing.job.result()
        {
            let tab = reviewing.tab;
            let arm = reviewing.arm && self.tabs.focus == tab && self.picker.is_none();
            self.reviewing = None;
            if let Some(view) = self.tabs.get_mut(tab) {
                match result {
                    Ok(action) => {
                        view.view = viewer(action.markdown());
                        if arm {
                            self.approval = Some((tab, action));
                        }
                    }
                    Err(error) => {
                        view.view = viewer(&format!(
                            "# Preview unavailable\n\n{}",
                            inline(&error.to_string())
                        ))
                    }
                }
            }
        }
        if let Some((tab, job)) = &mut self.applying
            && let Some(result) = job.result()
        {
            let tab = *tab;
            self.applying = None;
            let report = match result {
                Ok(ActionResult::Initialized) => {
                    self.exit = Some(Exit::Initialized);
                    return;
                }
                Ok(ActionResult::Decision(receipt)) => format!(
                    "# Decision recorded\n\nNo run or commit was started. Maerg receipt: {}.",
                    inline(&receipt.to_string_lossy())
                ),
                Err(error) => format!(
                    "# Action outcome not confirmed\n\n{}\n\nInspect project state and retained evidence in Bark or the CLI before retrying. Krona did not retry.",
                    inline(&error.to_string())
                ),
            };
            if let Some(view) = self.tabs.get_mut(tab) {
                view.view = viewer(&report);
            }
            self.log(report);
            self.status = "Action dispatch returned • inspect the outcome".into();
        }
        if let Some(reading) = &mut self.reading
            && let Some(result) = reading.job.result()
        {
            let tab = reading.tab;
            let watch = reading.watch;
            self.reading = None;
            let mut result = result.unwrap_or_else(|error| ReadResult {
                markdown: format!(
                    "# Inspection unavailable\n\n{}\n",
                    inline(&error.to_string())
                ),
                cursor: None,
            });
            if watch {
                result.markdown.push_str(
                    "\nRead-only observation · updates every 3 seconds · Ctrl+W detaches.\n",
                );
            }
            if tab == 1 {
                self.log(result.markdown);
            } else if let Some(view) = self.views.get_mut(&tab) {
                view.cursor = result.cursor;
                view.refresh_at = Instant::now() + Duration::from_secs(3);
                if view.markdown.as_ref() != Some(&result.markdown) {
                    if let Some(tab) = self.tabs.get_mut(tab) {
                        tab.view = viewer(&result.markdown);
                    }
                    view.markdown = Some(result.markdown);
                }
            }
        }
        let finished = self.generation.as_mut().and_then(Job::result);
        if let Some(notices) = self.notices.take() {
            for notice in notices
                .try_iter()
                .take(if finished.is_some() { usize::MAX } else { 256 })
            {
                self.notice(notice);
            }
            if finished.is_none() {
                self.notices = Some(notices);
            }
        }
        if let Some(result) = finished {
            let boundary = self.interpreting.take();
            let cancelled = self
                .generation
                .as_ref()
                .is_some_and(|job| job.cancel.is_cancelled());
            self.generation = None;
            self.draft_answer.clear();
            self.reasoning.clear();
            self.change = true;
            match result {
                Ok(Turn {
                    navigator,
                    request,
                    handoff,
                    profile,
                }) if !cancelled => {
                    self.profile = NavigatorProfile(profile);
                    self.navigator = (self.native.is_none()
                        || (handoff.is_none() && self.current_request.is_some()))
                    .then_some(navigator);
                    self.status = "Agent ready".into();
                    let operator = self.current_request.take();
                    let interpreted = match (boundary.as_deref(), self.native.as_mut()) {
                        (Some(id), Some(native)) => native.interpreted(id),
                        _ => Ok(()),
                    };
                    let admission_allowed = interpreted.is_ok();
                    if let Err(error) = interpreted {
                        self.message(&format!(
                            "Bark interpretation could not be recorded: {error}"
                        ));
                    }
                    if let (Some(handoff), Some(operator), Some(native)) =
                        (handoff, operator, self.native.as_mut())
                        && admission_allowed
                    {
                        match native.admit(&operator, boundary.as_deref(), handoff) {
                            Ok(id) => {
                                self.handoff = Some((id, operator));
                                self.message(
                                    "Bark accepted the request. Ctrl+B opens the command session.",
                                );
                            }
                            Err(error) => {
                                self.message(&format!("Bark did not start the request: {error}"))
                            }
                        }
                    }
                    let allowed = std::mem::take(&mut self.allow_workspace_request);
                    if let Some(request) = request {
                        if allowed {
                            self.workspace_request(request);
                        } else {
                            self.message("Workspace request deferred. Ask again when ready.");
                        }
                    }
                }
                Ok(_) => self.message("Navigator turn cancelled"),
                Err(error) => {
                    if let Some(app) = &mut self.navigator_view {
                        app.push_event(sav::runtime::Event::Failed(error.to_string()));
                    }
                    self.pending = None;
                    self.message(&error.to_string());
                }
            }
        }
        self.receive_native();
        if self.native.as_ref().is_some_and(|host| host.initialized()) {
            self.exit = Some(Exit::Initialized);
        }
        if self.generation.is_none() && self.exit.is_none() {
            if let Some((input, request, boundary)) = self.continuation.take() {
                self.start_navigator(input, Some(request), Some(boundary));
            } else if let Some(prompt) = self.pending.take() {
                self.ask(prompt);
            }
        }
        self.receive_continuity();
        if self.reading.is_none()
            && let Some((id, view)) = self
                .views
                .iter()
                .filter(|(_, view)| view.watch && view.refresh_at <= Instant::now())
                .min_by_key(|(_, view)| view.refresh_at)
        {
            self.start_read(view.read.clone(), *id, true);
        }
        if self
            .approval
            .as_ref()
            .is_some_and(|(tab, _)| *tab != self.tabs.focus)
        {
            self.disarm();
        }
    }

    fn notice(&mut self, notice: Notice) {
        match notice {
            Notice::Attempt => {
                self.draft_answer.clear();
                self.reasoning.clear();
            }
            Notice::Text(text) => {
                append_bounded(&mut self.draft_answer, &text);
                if let Some(app) = &mut self.navigator_view {
                    app.push_event(sav::runtime::Event::Text(text));
                }
            }
            Notice::Reasoning(text) => {
                if let Some(app) = &mut self.navigator_view {
                    app.push_event(sav::runtime::Event::Reasoning(text));
                } else {
                    append_bounded(&mut self.reasoning, &text);
                }
            }
            Notice::Session(event) => {
                if let Some(app) = &mut self.navigator_view {
                    app.push_event(*event);
                }
            }
            Notice::CommandStarted(arguments) => self.command_started(&arguments),
            Notice::CommandResult { status, response } => self.command_result(&status, &response),
            Notice::Tool { name, args, result } => {
                match presentation::tool_read(name, &args, &result) {
                    Ok(markdown) => {
                        let id = self.next_tool_read;
                        self.next_tool_read += 1;
                        if let Some(app) = &mut self.navigator_view {
                            app.push_event(sav::runtime::Event::Note(markdown.clone()));
                        }
                        self.tool_reads.push_back(ToolRead {
                            id,
                            name,
                            available: result.get("data").is_some(),
                            markdown,
                        });
                        if self.tool_reads.len() > 12 {
                            self.tool_reads.pop_front();
                        }
                        if self.native.is_none() {
                            self.log(format!(
                                "**Read {id}:** {} · ask to inspect this read for details\n",
                                inline(name)
                            ));
                        }
                    }
                    Err(error) => self.message(&format!("Cannot display tool detail: {error}")),
                }
            }
            Notice::Answer(answer) => {
                let mut answer_text = String::new();
                if let Some(app) = &mut self.navigator_view {
                    app.push_event(sav::runtime::Event::Finished {
                        message: answer.clone(),
                    });
                } else if self.thinking == Thinking::Expanded && !self.reasoning.is_empty() {
                    answer_text.push_str(&format!(
                        "**Provider reasoning**\n\n{}\n",
                        blad::presentation::fenced(&self.reasoning, "text")
                    ));
                } else if self.thinking != Thinking::Hidden && !self.reasoning.is_empty() {
                    answer_text.push_str("**Provider reasoning collapsed**\n\n");
                }
                answer_text.push_str("### Navigator\n\n");
                append_bounded(&mut answer_text, &answer);
                self.draft_answer.clear();
                self.reasoning.clear();
                self.log(answer_text);
            }
        }
        self.change = true;
    }
}

fn append_bounded(target: &mut String, part: &str) {
    const MAX: usize = 24 * 1024;
    if target.len() >= MAX {
        return;
    }
    let space = MAX - target.len();
    if part.len() > space {
        target.push_str(&part[..part.floor_char_boundary(space)]);
        target.push_str("\n\n[Display truncated]\n");
    } else {
        target.push_str(part);
    }
}
