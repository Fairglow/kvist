//! Krona, Skott's restricted conversational workspace for the Kvist host.

mod approval;
mod bookmark;
mod continuity;
mod mcp;
mod navigator;
mod presentation;
mod tabs;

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

use blad::Viewport;
use crossterm::{
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers,
    },
    execute,
    terminal::{EnterAlternateScreen, enable_raw_mode},
};
use ratatui::{
    Terminal,
    backend::{Backend, CrosstermBackend},
    layout::{Constraint, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Widget},
};
use sav::{CancellationToken, registry::ResolvedProfile};
use serde_json::{Value, json};
use tui_textarea::TextArea;

pub use approval::{PreparedDecision, PreparedInitialization};

use self::{
    approval::{ActionResult, PreparedAction},
    mcp::Project,
    navigator::{Navigator, Notice},
    presentation::{detail, inline, title},
    tabs::{Tabs, viewer},
};

const HELP: &str = "\
# Krona · Kvist workspace

The navigator is read-only. Inspect the project without a model, or use
`:setup [PROFILE]` to inspect your local model binding, then `:enable`
to allow the listed model to answer a question.

| Command | What it does |
| --- | --- |
| `:init` | Preview the scaffold in an empty directory before initializing |
| `:status [COMPONENT]` | Component status and blockers |
| `:task COMPONENT TASK` | Task details and dependencies |
| `:decisions [COMPONENT]` / `:decision COMPONENT TASK` | Paused work and decision context |
| `:review COMPONENT PLAN-ID` | Inspect an existing exact paused-task plan in a trusted panel |
| `:proposals [COMPONENT]` / `:proposal RFC-ID` | Proposal inbox or revision |
| `:open LOCATOR` | Open a workflow document, ADR, or RFC in Blad |
| `:watch COMPONENT` | Observe retained run state (does not run or cancel work) |
| `:bookmark` / `:reopen` | Save or reopen the last document or observer view for this checkout |
| `:refresh` / `:next` | Refresh the current detail or show the next page |
| `:tool` | Inspect the latest navigator tool call and result |
| `:tabs [FILTER]` / `:tab SLOT` | Search or switch tabs |
| `:pin` / `:promote` / `:close` | Manage the current tab |
| `:thinking MODE` | auto-compact, collapsed, expanded, hidden |
| `:check` | Send a synthetic, tool-free test to the profile disclosed by `:setup` |
| `:cancel` / `:disable` | Cancel the turn or disable inference for this window |
| `:bark` / `:quit` | Open Bark in this directory or leave |

F1–F11 switch slots, F12 opens the picker. Ctrl+Tab cycles tabs. Use
PageUp/PageDown to scroll, Ctrl+C to cancel or quit. Command and tool
results are rendered through Blad. To change workflow state, use Bark
or a direct `kvist` command.
";

type ProfileLookup = dyn Fn(Option<&str>) -> io::Result<ResolvedProfile> + Send + Sync;
type PreviewLookup = dyn Fn(&str, &str) -> io::Result<PreparedDecision> + Send + Sync;
type InitializationLookup = dyn Fn() -> io::Result<PreparedInitialization> + Send + Sync;

/// How the terminal workspace finished.
pub enum Exit {
    /// Restore the caller's terminal and exit.
    Quit,
    /// Restore the terminal before the caller opens Bark at the same scope.
    Bark,
    /// Restore the terminal before the caller reopens the initialized project.
    Initialized,
}

/// Opens the Krona terminal workspace without starting inference.
///
/// `executable` is the caller's trusted absolute Kvist binary, not a project
/// command. `project` is the canonical project directory, or `None` for
/// offline guidance outside a project. `resolve_profile` must do local
/// configuration reads only; it runs on explicit setup, off the UI thread.
/// `prepare_decision` reads an existing, authenticated preview and binds its
/// guarded apply capability. Skott does not run it from a tool or model turn.
/// `prepare_initialization` acts the same way for a new project. It must not
/// write before the separate terminal confirmation.
///
/// # Errors
///
/// Returns an I/O error if terminal setup, the event loop, or terminal
/// restoration fails. Project inspection and provider errors are shown inside
/// the workspace without disabling the terminal controls.
pub fn run(
    executable: PathBuf,
    project: Option<PathBuf>,
    directory: &Path,
    resolve_profile: impl Fn(Option<&str>) -> io::Result<ResolvedProfile> + Send + Sync + 'static,
    prepare_decision: impl Fn(&str, &str) -> io::Result<PreparedDecision> + Send + Sync + 'static,
    prepare_initialization: impl Fn() -> io::Result<PreparedInitialization> + Send + Sync + 'static,
) -> io::Result<Exit> {
    let project = project.map(Project::pin).transpose()?;
    enable_raw_mode()?;
    let mut restore = crate::tui::TerminalRestore(true);
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let mut paste = BracketedPaste::enable()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;
    let mut app = Workspace::new(
        executable,
        project,
        directory,
        Arc::new(resolve_profile),
        Arc::new(prepare_decision),
        Arc::new(prepare_initialization),
    );
    if app.root.is_some() {
        app.start_read(Read::tool("kvist.status", json!({})), 1, false);
    }
    let result = event_loop(&mut terminal, &mut app);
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
        if app.initialized {
            return Ok(Exit::Initialized);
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
}
struct Reviewing {
    tab: u64,
    arm: bool,
    job: Job<PreparedAction>,
}

struct Workspace {
    executable: PathBuf,
    root: Option<Project>,
    directory: PathBuf,
    resolver: Arc<ProfileLookup>,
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
    last_tool: Option<(String, String)>,
    reading: Option<Reading>,
    setup: Option<Job<ResolvedProfile>>,
    checking: Option<Job<()>>,
    bookmark: Option<Job<continuity::BookmarkResult>>,
    profile: Option<ResolvedProfile>,
    active: bool,
    navigator: Option<Navigator>,
    generation: Option<Job<Navigator>>,
    notices: Option<Receiver<Notice>>,
    pending: Option<String>,
    reviewing: Option<Reviewing>,
    approval: Option<(u64, PreparedAction)>,
    approval_visible: bool,
    applying: Option<(u64, Job<ActionResult>)>,
    initialized: bool,
}

impl Workspace {
    fn new(
        executable: PathBuf,
        root: Option<Project>,
        directory: &Path,
        resolver: Arc<ProfileLookup>,
        preview: Arc<PreviewLookup>,
        initialize: Arc<InitializationLookup>,
    ) -> Self {
        let transcript = VecDeque::from([if root.is_some() {
            "# Krona · Kvist workspace\n\nUse `:status`, `:help` or `:setup [PROFILE]`. No model is running.\n".to_owned()
        } else {
            "# Krona · Kvist workspace\n\nNo Kvist project was found. Use `:init` to preview a scaffold in an empty directory, open Krona from an existing project, or use `:bark`. Nothing has been written.\n\nUse `:help` for keys.\n".to_owned()
        }]);
        Self {
            executable,
            root,
            directory: directory.to_owned(),
            resolver,
            preview,
            initialize,
            tabs: Tabs::new(""),
            views: BTreeMap::new(),
            picker: None,
            editor: TextArea::default(),
            status: "Offline • :help".into(),
            transcript,
            follow: true,
            change: true,
            jump_bottom: false,
            draft_answer: String::new(),
            reasoning: String::new(),
            thinking: Thinking::Auto,
            last_tool: None,
            reading: None,
            setup: None,
            checking: None,
            bookmark: None,
            profile: None,
            active: false,
            navigator: None,
            generation: None,
            notices: None,
            pending: None,
            reviewing: None,
            approval: None,
            approval_visible: false,
            applying: None,
            initialized: false,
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
            self.message("An inspection is already in progress; wait or press :cancel");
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
        let executable = self.executable.clone();
        match Job::spawn("krona-reader", move |cancel| {
            read.load(&executable, &root, &cancel)
        }) {
            Ok(job) => self.reading = Some(Reading { tab, watch, job }),
            Err(error) => self.message(&format!("Unable to start Maerg inspection: {error}")),
        }
    }

    fn refresh(&mut self, next: bool) {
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

    fn setup(&mut self, name: Option<String>) {
        if self.root.is_none() {
            self.message("Navigator setup requires a Kvist project");
            return;
        }
        if self.generation.is_some() || self.setup.is_some() || self.checking.is_some() {
            self.message("Finish or cancel the current navigator operation before setup");
            return;
        }
        self.active = false;
        self.profile = None;
        self.navigator = None;
        let resolver = Arc::clone(&self.resolver);
        match Job::spawn("krona-profile", move |_| resolver(name.as_deref())) {
            Ok(job) => {
                self.setup = Some(job);
                self.status = "Reading local profile configuration…".into();
            }
            Err(error) => self.message(&format!("Cannot read profile: {error}")),
        }
    }

    fn ask(&mut self, prompt: String) {
        if self.checking.is_some() {
            self.message("Finish or cancel the provider check before submitting a question");
            return;
        }
        if !self.active {
            self.message("Navigator is offline. Use :setup [PROFILE], then :enable, or :help for offline commands.");
            return;
        }
        if prompt.len() > 4096 {
            self.message("Question exceeds 4 KiB; shorten it before resubmitting");
            return;
        }
        if self.generation.is_some() {
            if self.pending.is_none() {
                self.pending = Some(prompt);
                self.status = "One question queued • :cancel clears it".into();
            } else {
                self.message(
                    "One question is already queued; submit again when the current turn finishes",
                );
            }
            return;
        }
        let (Some(root), Some(profile)) = (self.root.clone(), self.profile.clone()) else {
            self.message("Navigator lacks a pinned project or profile");
            return;
        };
        self.tabs.select(1);
        self.follow = true;
        self.log(format!(
            "### You\n\n{}\n",
            blad::presentation::fenced(&prompt, "text")
        ));
        self.status = "Navigator working • :cancel".into();
        let executable = self.executable.clone();
        let previous = self.navigator.take();
        let (send, receive) = mpsc::channel();
        match Job::spawn("krona-navigator", move |cancel| {
            Navigator::ask(
                previous,
                &profile,
                &executable,
                &root,
                prompt,
                &send,
                &cancel,
            )
        }) {
            Ok(job) => {
                self.generation = Some(job);
                self.notices = Some(receive);
            }
            Err(error) => self.message(&format!("Unable to start navigator: {error}")),
        }
    }

    fn cancel(&mut self) -> bool {
        self.pending = None;
        if let Some(job) = &self.generation {
            job.cancel.cancel();
            self.status = "Cancelling navigator…".into();
            true
        } else if let Some(job) = &self.checking {
            job.cancel.cancel();
            self.status = "Cancelling provider check…".into();
            true
        } else if let Some(reading) = &self.reading {
            reading.job.cancel.cancel();
            self.status = "Cancelling inspection…".into();
            true
        } else {
            false
        }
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
            self.message("This window already has a project. Inspect its state with :status.");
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
        if !self.approval_visible {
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
                    self.initialized = true;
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
        if let Some(result) = self.setup.as_mut().and_then(Job::result) {
            self.setup = None;
            match result.and_then(|profile| {
                let native = profile.native().map_err(io::Error::other)?;
                let summary = json!({"profile":profile.name,"provider":native.provider.to_string(),
                    "model":native.model,"endpoint":native.base_url,"configuration":profile.source});
                Ok((profile, presentation::markdown(&summary)?))
            }) {
                Ok((profile, markdown)) => {
                    self.profile = Some(profile);
                    self.tabs.select(1);
                    self.follow = true;
                    self.log(format!("### Local navigator profile\n\n{markdown}\n\
                        `:check` sends only a synthetic, tool-free test and may load the displayed model. \
                        `:enable` allows this window to send your questions and bounded project query fields \
                        to the endpoint above. It can consume local provider compute; no inference has been sent.\n"));
                    self.status = "Profile ready • :enable to allow inference".into();
                }
                Err(error) => self.message(&format!("Navigator unavailable: {error}. Choose :setup PROFILE or configure a native profile with kvist agent setup.")),
            }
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
                    "\nRead-only observation • updates every 3 seconds • `:close` detaches.\n",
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
            self.generation = None;
            self.draft_answer.clear();
            self.reasoning.clear();
            self.change = true;
            match result {
                Ok(navigator) => {
                    if self.active {
                        self.navigator = Some(navigator);
                    }
                    self.status = "Navigator ready • :tool inspects the last read".into();
                    if let Some(prompt) = self.pending.take() {
                        self.ask(prompt);
                    }
                }
                Err(error) => {
                    self.pending = None;
                    self.message(&error.to_string());
                }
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
            Notice::Text(text) => append_bounded(&mut self.draft_answer, &text),
            Notice::Reasoning(text) => append_bounded(&mut self.reasoning, &text),
            Notice::Tool { name, args, result } => {
                let heading = format!("Tool: {name}");
                match detail(name, &args, &result) {
                    Ok(text) => self.last_tool = Some((heading, text)),
                    Err(error) => self.message(&format!("Cannot display tool detail: {error}")),
                }
                self.log(format!("**Read:** {} · `:tool` for detail\n", inline(name)));
            }
            Notice::Answer(answer) => {
                let mut answer_text = String::new();
                if self.thinking == Thinking::Expanded && !self.reasoning.is_empty() {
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

    fn command(&mut self, input: &str) -> Option<Exit> {
        let (verb, tail) = input
            .split_once(char::is_whitespace)
            .map_or((input, ""), |(verb, tail)| (verb, tail.trim()));
        let pair = || {
            tail.rsplit_once(char::is_whitespace)
                .map(|(a, b)| (a.trim(), b))
        };
        match verb {
            ":quit" | ":exit" if tail.is_empty() => return self.leave(Exit::Quit),
            ":bark" if tail.is_empty() => return self.leave(Exit::Bark),
            ":help" if tail.is_empty() => {
                self.open("help".into(), "Help".into(), HELP);
            }
            ":init" if tail.is_empty() => self.initialize(),
            ":status" => {
                self.open_read(Read::tool("kvist.status", optional_component(tail)), false)
            }
            ":task" | ":decision" => {
                if let Some((component, task)) = pair().filter(|(_, task)| !task.is_empty()) {
                    let name = if verb == ":task" {
                        "kvist.task_get"
                    } else {
                        "sovra.get"
                    };
                    self.open_read(
                        Read::tool(name, json!({"component":component,"task_id":task})),
                        false,
                    );
                } else {
                    self.message("Use :task COMPONENT TASK or :decision COMPONENT TASK");
                }
            }
            ":decisions" => {
                self.open_read(Read::tool("sovra.list", optional_component(tail)), false)
            }
            ":review" => match tail.rsplit_once(char::is_whitespace) {
                Some((component, plan)) if !component.trim().is_empty() && !plan.is_empty() => {
                    self.review(component.trim().into(), plan.into())
                }
                _ => self.message(
                    "Use :review COMPONENT PLAN-ID after preparing a decision in Bark or the CLI",
                ),
            },
            ":proposals" => {
                self.open_read(Read::tool("forma.list", optional_component(tail)), false)
            }
            ":proposal" if !tail.is_empty() => {
                self.open_read(Read::tool("forma.get", json!({"id":tail})), false)
            }
            ":open" if !tail.is_empty() => self.open_read(Read::Document(tail.into()), false),
            ":watch" if !tail.is_empty() => {
                self.open_read(Read::tool("kvist.run_get", json!({"component":tail})), true)
            }
            ":next" if tail.is_empty() => self.refresh(true),
            ":refresh" if tail.is_empty() => self.refresh(false),
            ":setup" => self.setup((!tail.is_empty()).then(|| tail.to_owned())),
            ":check" if tail.is_empty() => self.check_profile(),
            ":bookmark" | ":reopen" if tail.is_empty() => self.bookmark(verb == ":reopen"),
            ":enable" if tail.is_empty() => {
                if self.profile.is_some() && self.generation.is_none() {
                    self.active = true;
                    self.message("Navigator enabled for this window. Type a question.");
                } else {
                    self.message("Inspect the local profile with :setup before enabling inference");
                }
            }

            ":disable" if tail.is_empty() => {
                self.active = false;
                self.navigator = None;
                self.pending = None;
                if let Some(job) = &self.generation {
                    job.cancel.cancel();
                }
                if let Some(job) = &self.checking {
                    job.cancel.cancel();
                }
                self.message("Navigator disabled; local inspection remains available");
            }
            ":cancel" if tail.is_empty() => {
                if self.approval.is_some() || self.reviewing.is_some() {
                    self.disarm();
                } else if !self.cancel() {
                    self.message("No work to cancel");
                }
            }
            ":tabs" | ":pick" => self.show_picker(tail),
            ":tab" => match tail.parse::<u8>() {
                Ok(slot @ 1..=11) => self.tabs.by_slot(slot),
                _ => self.message("Use :tab 1 through :tab 11, or :tabs for overflow"),
            },
            ":close" if tail.is_empty() => {
                let id = self.tabs.focus;
                if id == 1 {
                    self.message("F1 is the fixed navigator tab");
                } else {
                    if let Some(active) = &self.reading
                        && active.tab == id
                    {
                        active.job.cancel.cancel();
                    }
                    self.views.remove(&id);
                    self.tabs.close(id);
                }
            }
            ":pin" if tail.is_empty() => {
                if let Some(tab) = self.tabs.get_mut(self.tabs.focus)
                    && tab.id != 1
                {
                    tab.pinned = !tab.pinned;
                }
            }
            ":promote" if tail.is_empty() => self.tabs.promote(),
            ":thinking" => {
                let mode = match tail {
                    "auto-compact" => Thinking::Auto,
                    "collapsed" => Thinking::Collapsed,
                    "expanded" => Thinking::Expanded,
                    "hidden" => Thinking::Hidden,
                    _ => {
                        self.message("Use :thinking auto-compact, collapsed, expanded, or hidden");
                        return None;
                    }
                };
                self.thinking = mode;
                self.change = true;
            }
            ":tool" if tail.is_empty() => {
                if let Some((title, body)) = self.last_tool.clone() {
                    if let Some(id) = self.open("tool".into(), title.clone(), &body)
                        && let Some(tab) = self.tabs.get_mut(id)
                    {
                        tab.title = title;
                        tab.view = viewer(&body);
                    }
                } else {
                    self.message("The navigator has not completed a tool read");
                }
            }
            _ => self.message("Unknown or incomplete workspace command; use :help"),
        }
        None
    }

    fn leave(&mut self, exit: Exit) -> Option<Exit> {
        if self.applying.is_some() {
            self.message(
                "Wait for Maerg to record the action outcome; there is no automatic retry",
            );
            None
        } else {
            Some(exit)
        }
    }

    fn show_picker(&mut self, filter: &str) {
        self.picker = Some(Picker {
            filter: filter.into(),
            selected: 0,
        });
        let selected = self
            .pick_ids()
            .iter()
            .position(|id| *id == self.tabs.focus)
            .unwrap_or_default();
        if let Some(picker) = &mut self.picker {
            picker.selected = selected;
        }
    }

    fn pick_ids(&self) -> Vec<u64> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        let filter = picker.filter.to_lowercase();
        self.tabs
            .contents
            .iter()
            .filter(|tab| tab.title.to_lowercase().contains(&filter))
            .map(|tab| tab.id)
            .collect()
    }

    fn event(&mut self, event: Event) -> Option<Exit> {
        let previous = self.tabs.focus;
        let exit = self.handle_event(event);
        if self.tabs.focus != previous || self.picker.is_some() {
            // Opening a review selects its new tab; that selection is the
            // originating request and does not disarm the new review.
            if !self
                .reviewing
                .as_ref()
                .is_some_and(|review| review.tab == self.tabs.focus && review.arm)
                || self.picker.is_some()
            {
                self.disarm();
            }
        }
        exit
    }

    fn handle_event(&mut self, event: Event) -> Option<Exit> {
        if let Event::Paste(text) = event {
            if self.picker.is_none() {
                let free =
                    4096usize.saturating_sub(self.editor.lines().iter().map(String::len).sum());
                let text: String = text.chars().filter(|c| !c.is_control()).collect();
                if text.len() > free {
                    self.message("Pasted input was truncated at the workspace composer limit");
                }
                self.editor
                    .insert_str(&text[..text.floor_char_boundary(free.min(text.len()))]);
            }
            return None;
        }
        let Event::Key(key) = event else {
            return None;
        };
        if key.kind == KeyEventKind::Release {
            return None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            if self.approval.is_some() || self.reviewing.as_ref().is_some_and(|review| review.arm) {
                self.disarm();
                return None;
            }
            return if self.cancel() {
                None
            } else {
                self.leave(Exit::Quit)
            };
        }
        if ctrl && key.code == KeyCode::Char('y') && key.kind == KeyEventKind::Press {
            self.apply();
            return None;
        }
        if self.picker.is_some() {
            self.pick_key(key);
            return None;
        }
        match key.code {
            KeyCode::F(12) => self.show_picker(""),
            KeyCode::F(slot @ 1..=11) => self.tabs.by_slot(slot),
            KeyCode::Tab | KeyCode::BackTab if ctrl => self
                .tabs
                .cycle(key.code == KeyCode::BackTab || key.modifiers.contains(KeyModifiers::SHIFT)),
            KeyCode::Char(digit @ '0'..='9') if key.modifiers.contains(KeyModifiers::ALT) => {
                self.tabs
                    .by_slot(if digit == '0' { 10 } else { digit as u8 - b'0' });
            }
            KeyCode::Esc if self.approval.is_some() || self.reviewing.is_some() => self.disarm(),
            KeyCode::Esc if self.generation.is_some() || self.checking.is_some() => {
                self.cancel();
            }
            KeyCode::Enter => {
                let input = self.editor.lines().join("\n").trim().to_owned();
                self.editor = TextArea::default();
                if input.starts_with(':') {
                    return self.command(&input);
                }
                if !input.is_empty() {
                    self.ask(input);
                }
            }
            KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Home
            | KeyCode::End
                if self.editor.lines().iter().all(String::is_empty) =>
            {
                if self.tabs.focus == 1 {
                    self.follow = key.code == KeyCode::End;
                }
                if let Some(tab) = self.tabs.get_mut(self.tabs.focus) {
                    let key = match key.code {
                        KeyCode::Home => KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
                        KeyCode::End => KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE),
                        _ => key,
                    };
                    tab.view.handle_event(&Event::Key(key));
                }
            }
            _ if key.code != KeyCode::Esc
                && (self.editor.lines().iter().map(String::len).sum::<usize>() < 4096
                    || !matches!(key.code, KeyCode::Char(_))) =>
            {
                self.editor.input(key);
            }
            _ => {}
        }
        None
    }

    fn pick_key(&mut self, key: KeyEvent) {
        let ids = self.pick_ids();
        let Some(picker) = &mut self.picker else {
            return;
        };
        match key.code {
            KeyCode::Esc | KeyCode::F(12) => self.picker = None,
            KeyCode::Up => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Down => {
                picker.selected = (picker.selected + 1).min(ids.len().saturating_sub(1))
            }
            KeyCode::Enter => {
                if let Some(id) = ids.get(picker.selected) {
                    self.tabs.select(*id);
                }
                self.picker = None;
            }
            KeyCode::Backspace => {
                picker.filter.pop();
                picker.selected = 0;
            }
            KeyCode::Char(c) if !c.is_control() && picker.filter.len() < 160 => {
                picker.filter.push(c);
                picker.selected = 0;
            }
            _ => {}
        }
    }

    fn draw(&mut self, frame: &mut ratatui::Frame<'_>) {
        let [header, main, status, composer, scope] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let width = usize::from(header.width);
        let mut row = vec![Span::styled(
            " Krona ",
            Style::default().add_modifier(Modifier::BOLD),
        )];
        let mut used = 7;
        let mut tabs: Vec<_> = self
            .tabs
            .contents
            .iter()
            .filter_map(|tab| tab.slot.map(|slot| (slot, tab)))
            .collect();
        tabs.sort_by_key(|(slot, _)| *slot);
        let mut hidden = self.tabs.contents.len() - tabs.len();
        for (slot, tab) in tabs {
            let label = format!(
                " F{slot} {}{} ",
                short(&tab.title, 18),
                if tab.id == 1 && self.generation.is_some() {
                    "*"
                } else {
                    ""
                }
            );
            let cells = unicode_width::UnicodeWidthStr::width(label.as_str());
            if used + cells + 12 > width {
                hidden += 1;
                continue;
            }
            used += cells;
            row.push(Span::styled(
                label,
                if tab.id == self.tabs.focus {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                },
            ));
        }
        row.push(Span::raw(if hidden > 0 {
            format!(" +{hidden} F12")
        } else {
            " F12 Tabs".into()
        }));
        frame.render_widget(Line::from(row), header);
        if self.follow && self.change {
            self.update_transcript();
        }
        let viewport = Viewport {
            top: main.y,
            left: main.x,
            width: main.width,
            height: main.height,
        };
        let mut location = String::new();
        if let Some(picker) = &self.picker {
            let ids = self.pick_ids();
            let page_start = picker
                .selected
                .saturating_sub(usize::from(main.height).saturating_sub(5));
            let entries = ids
                .iter()
                .enumerate()
                .skip(page_start)
                .filter_map(|(index, id)| {
                    let tab = self.tabs.contents.iter().find(|tab| tab.id == *id)?;
                    let slot = tab
                        .slot
                        .map_or_else(|| "overflow".into(), |number| format!("F{number}"));
                    Some(format!(
                        "- {} {}: {}{}\n",
                        if picker.selected == index {
                            "**→**"
                        } else {
                            " "
                        },
                        slot,
                        inline(&tab.title),
                        if tab.pinned { " (pinned)" } else { "" }
                    ))
                })
                .collect::<String>();
            let report = format!(
                "# Tabs\n\nFilter: {} · Up/Down, Enter, Esc\n\n{entries}",
                inline(&picker.filter)
            );
            viewer(&report).render(viewport, frame.buffer_mut());
        } else if let Some(tab) = self.tabs.get_mut(self.tabs.focus) {
            tab.view.render(viewport, frame.buffer_mut());
            if tab.id == 1 && self.jump_bottom {
                tab.view.handle_event(&Event::Key(KeyEvent::new(
                    KeyCode::Char('G'),
                    KeyModifiers::NONE,
                )));
                tab.view.render(viewport, frame.buffer_mut());
                self.jump_bottom = false;
            }
            location = tab.view.location_summary();
        }
        self.approval_visible = false;
        if let Some((_, approval)) = self
            .approval
            .as_ref()
            .filter(|(tab, _)| *tab == self.tabs.focus && self.picker.is_none())
        {
            self.approval_visible =
                main.height >= 3 && usize::from(status.width) >= approval.footer().len();
            let footer = if self.approval_visible {
                approval.footer()
            } else {
                " Enlarge terminal to confirm "
            };
            frame.render_widget(
                Line::styled(
                    footer,
                    Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD),
                ),
                status,
            );
        } else {
            frame.render_widget(
                Paragraph::new(short(
                    &format!("{location}  {}", self.status),
                    usize::from(status.width),
                )),
                status,
            );
        }
        self.editor.render(composer, frame.buffer_mut());
        let path = self
            .root
            .as_ref()
            .map_or(self.directory.as_path(), |project| project.path.as_path())
            .to_string_lossy();
        frame.render_widget(
            Line::raw(short(
                &format!(" {}  •  Enter submit   :help", path),
                usize::from(scope.width),
            )),
            scope,
        );
    }

    fn update_transcript(&mut self) {
        let mut body = self
            .transcript
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n\n");
        if self.thinking != Thinking::Hidden && !self.reasoning.is_empty() {
            body.push_str("\n\n**Provider reasoning**\n\n");
            if self.thinking == Thinking::Expanded
                || (self.thinking == Thinking::Auto && self.draft_answer.is_empty())
            {
                body.push_str(&blad::presentation::fenced(&self.reasoning, "text"));
            } else {
                body.push_str("Collapsed.\n");
            }
        }
        if !self.draft_answer.is_empty() {
            body.push_str("\n\n### Navigator · streaming\n\n");
            body.push_str(&self.draft_answer);
        }
        if let Some(tab) = self.tabs.get_mut(1) {
            tab.view = viewer(&body);
            self.jump_bottom = true;
        }
        self.change = false;
    }
}

fn optional_component(component: &str) -> Value {
    if component.is_empty() {
        json!({})
    } else {
        json!({"component":component})
    }
}

fn short(text: &str, limit: usize) -> String {
    crate::error::terminal_text(text)
        .chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect()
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
