//! What an agent did in a chat, read from the transcript it keeps on this computer: what it was
//! asked, the files it edited and the commands it ran, with the moment of each.
//!
//! Only reads, and only the lines added since the last time. Claude Code and Codex keep such a
//! file; the formats are theirs and change, so an unknown line is skipped and a missing field
//! means "not known", never a guess.

use rulo_agents::AgentKind;
use rulo_agents::quota::parse_iso8601_utc_to_unix;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// A huge chat is read from its start, for the objective, and from its end. Reading takes about
/// a second per gigabyte, so this only keeps the odd one from holding the thread.
const HEAD: u64 = 1024 * 1024;
const TAIL: u64 = 256 * 1024 * 1024;
/// Longer lines carry pictures or whole files.
const MAX_LINE: usize = 4 * 1024 * 1024;
const MAX_ASKS: usize = 60;
const MAX_ASK: usize = 4000;
const MAX_COMMANDS: usize = 150;
const MAX_FILES: usize = 500;
const MAX_STEPS: usize = 100;
const MAX_STEP: usize = 300;
const MAX_DECISIONS: usize = 40;
const MAX_ERROR: usize = 600;
const MAX_MESSAGE: usize = 4000;

/// Seconds since 1970, as in the transcripts.
pub type At = u64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    pub text: String,
    pub at: At,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Progress {
    Todo,
    Doing,
    Done,
}

/// A step of the plan the agent keeps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub text: String,
    pub progress: Progress,
    /// When it got there.
    pub at: At,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileTouch {
    pub first: At,
    pub last: At,
    pub edits: u32,
    pub created: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Running,
    Passed,
    Failed,
    /// It ended, but nothing says how.
    Unclear,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandRun {
    pub command: String,
    pub cwd: PathBuf,
    pub at: At,
    /// 0 while it runs.
    #[serde(default)]
    pub ended: At,
    pub outcome: Outcome,
    /// The end of the output of one that failed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    /// Everything the agent wrote and read, without what came from its cache.
    pub used: u64,
    /// Size of the conversation it sent the last time.
    pub context: u64,
    /// What fits in it, when the agent says so.
    pub window: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    /// What the user asked, oldest first. The first one is the objective.
    pub asks: Vec<Ask>,
    /// What the user chose when the agent asked.
    #[serde(default)]
    pub decisions: Vec<Ask>,
    #[serde(default)]
    pub plan: Vec<Step>,
    pub files: BTreeMap<PathBuf, FileTouch>,
    pub commands: Vec<CommandRun>,
    /// When the agent replaced its conversation with a summary.
    pub compactions: Vec<At>,
    pub last_message: String,
    pub tokens: Tokens,
    /// Tokens used by each model.
    #[serde(default)]
    pub models: BTreeMap<String, u64>,
    /// Bytes each tool put into the conversation.
    #[serde(default)]
    pub outputs: BTreeMap<String, u64>,
    pub last_event: At,
    pub turn_started: At,
    pub turn_ended: At,
    /// The version of the agent that wrote it.
    pub version: String,
    /// The middle of a long chat was left out.
    pub partial: bool,
}

impl Journal {
    pub fn objective(&self) -> Option<&str> {
        self.asks.first().map(|a| a.text.as_str())
    }

    /// When the agent last changed a file.
    pub fn last_edit(&self) -> At {
        self.files.values().map(|f| f.last).max().unwrap_or(0)
    }

    fn ask(&mut self, text: &str, at: At) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.turn_started = at;
        // Codex writes the same message in two forms.
        let text = clip(text, MAX_ASK);
        if self
            .asks
            .last()
            .is_some_and(|a| a.text == text && at.abs_diff(a.at) < 5)
        {
            return;
        }
        self.asks.push(Ask { text, at });
        if self.asks.len() > MAX_ASKS {
            // The objective stays.
            self.asks.remove(1);
            self.partial = true;
        }
    }

    /// The whole plan again, as agents write it. What did not move keeps its time.
    fn plan(&mut self, steps: impl Iterator<Item = (String, Progress)>, at: At) {
        let before = std::mem::take(&mut self.plan);
        let steps = steps.filter(|(text, _)| !text.trim().is_empty());
        self.plan = steps
            .take(MAX_STEPS)
            .map(|(text, progress)| {
                let text = clip(text.trim(), MAX_STEP);
                let same = |s: &&Step| s.text == text && s.progress == progress;
                let at = before.iter().find(same).map_or(at, |s| s.at);
                Step { text, progress, at }
            })
            .collect();
    }

    fn touch(&mut self, cwd: &Path, path: &str, created: bool, at: At) {
        if path.is_empty() {
            return;
        }
        let path = normalize(&cwd.join(path));
        let file = self.files.entry(path).or_insert_with(|| FileTouch {
            first: at,
            ..FileTouch::default()
        });
        file.last = file.last.max(at);
        file.edits += 1;
        file.created |= created;
        if self.files.len() > MAX_FILES
            && let Some(oldest) = self
                .files
                .iter()
                .min_by_key(|(_, f)| f.last)
                .map(|(p, _)| p.clone())
        {
            self.files.remove(&oldest);
            self.partial = true;
        }
    }

    fn run(&mut self, command: &str, cwd: &Path, at: At) {
        self.commands.push(CommandRun {
            command: clip(command.trim(), 2000),
            cwd: cwd.to_path_buf(),
            at,
            ended: 0,
            outcome: Outcome::Running,
            error: String::new(),
        });
        if self.commands.len() > MAX_COMMANDS {
            self.commands.remove(0);
        }
    }

    fn say(&mut self, text: &str) {
        if !text.trim().is_empty() {
            self.last_message = clip(text.trim(), MAX_MESSAGE);
        }
    }
}

/// Follows one transcript.
#[derive(Debug)]
pub struct Reader {
    agent: AgentKind,
    path: PathBuf,
    offset: u64,
    cwd: PathBuf,
    journal: Journal,
    /// Calls without a result yet: the tool's id and what to do when it arrives.
    calls: BTreeMap<String, Call>,
    /// Claude Code repeats the usage of a message on each of its lines.
    last_usage: String,
    /// The tool of each call that has no result yet.
    tools: BTreeMap<String, String>,
    /// The place in the plan of each task, by the number the agent gave it.
    tasks: BTreeMap<String, usize>,
    /// The model Codex works with now.
    model: String,
    tail: u64,
}

#[derive(Debug)]
enum Call {
    Edit {
        path: String,
    },
    /// Its place among the commands, counted from the time it started.
    Command {
        command: String,
        at: At,
    },
    Question,
    /// A new step of the plan.
    Task(String),
}

impl Reader {
    pub fn new(agent: AgentKind, path: PathBuf, cwd: PathBuf) -> Self {
        Self {
            agent,
            path,
            offset: 0,
            cwd,
            journal: Journal::default(),
            calls: BTreeMap::new(),
            last_usage: String::new(),
            tools: BTreeMap::new(),
            tasks: BTreeMap::new(),
            model: String::new(),
            tail: TAIL,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn journal(&self) -> &Journal {
        &self.journal
    }

    /// Reads what was added. Returns whether anything was.
    pub fn read(&mut self) -> bool {
        let Ok(mut file) = File::open(&self.path) else {
            return false;
        };
        let len = file.metadata().map_or(0, |m| m.len());
        if len < self.offset {
            // It was written again from the start.
            *self = Self::new(self.agent, self.path.clone(), self.cwd.clone());
        }
        if len == self.offset {
            return false;
        }
        if self.offset == 0 && len > HEAD + self.tail {
            self.read_lines(&mut file, HEAD);
            self.offset = len - self.tail;
            self.journal.partial = true;
            // The jump lands in the middle of a line.
            if file.seek(SeekFrom::Start(self.offset)).is_ok() {
                let mut rest = Vec::new();
                let skipped = BufReader::new(&file).read_until(b'\n', &mut rest);
                self.offset += skipped.unwrap_or(0) as u64;
            }
        }
        let before = self.offset;
        self.read_lines(&mut file, u64::MAX);
        self.offset != before
    }

    fn read_lines(&mut self, file: &mut File, budget: u64) {
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let (mut reader, mut line, mut read) = (BufReader::new(file), Vec::new(), 0);
        while read < budget {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                // The last line may still be being written.
                Ok(n) if n > 0 && line.ends_with(b"\n") => {
                    read += n as u64;
                    self.offset += n as u64;
                }
                _ => break,
            }
            if line.len() <= MAX_LINE
                && let Ok(value) = serde_json::from_slice::<Value>(&line)
            {
                self.observe(&value);
            }
        }
    }

    fn observe(&mut self, line: &Value) {
        let at = text(line, "timestamp")
            .and_then(parse_iso8601_utc_to_unix)
            .unwrap_or(self.journal.last_event);
        match self.agent {
            AgentKind::Claude => self.observe_claude(line, at),
            AgentKind::Codex => self.observe_codex(line, at),
            _ => return,
        }
        self.journal.last_event = self.journal.last_event.max(at);
    }

    fn observe_claude(&mut self, line: &Value, at: At) {
        if let Some(version) = text(line, "version") {
            self.journal.version = version.into();
        }
        if let Some(cwd) = text(line, "cwd") {
            self.cwd = cwd.into();
        }
        let content = &line["message"]["content"];
        match text(line, "type") {
            Some("user") => {
                for item in content.as_array().into_iter().flatten() {
                    if text(item, "type") == Some("tool_result") {
                        self.claude_result(item, &line["toolUseResult"], at);
                    }
                }
                if line["isSidechain"] != true && claude_human(line) {
                    let said = content.as_str().map(str::to_owned).unwrap_or_else(|| {
                        let texts = content.as_array().into_iter().flatten();
                        let texts: Vec<_> = texts.filter_map(|i| text(i, "text")).collect();
                        texts.join("\n")
                    });
                    self.journal.ask(&said, at);
                }
            }
            Some("assistant") => {
                for item in content.as_array().into_iter().flatten() {
                    match text(item, "type") {
                        Some("text") if line["isSidechain"] != true => {
                            self.journal.say(text(item, "text").unwrap_or_default());
                        }
                        Some("tool_use") => self.claude_call(item, at),
                        _ => {}
                    }
                }
                self.claude_usage(&line["message"]);
            }
            Some("system") => match text(line, "subtype") {
                Some("compact_boundary") => self.journal.compactions.push(at),
                Some("turn_duration") => self.journal.turn_ended = at,
                _ => {}
            },
            _ => {}
        }
    }

    fn claude_usage(&mut self, message: &Value) {
        let id = text(message, "id").unwrap_or_default();
        let usage = &message["usage"];
        let count = |key: &str| usage[key].as_u64().unwrap_or(0);
        if id.is_empty() || usage.is_null() {
            return;
        }
        let input = count("input_tokens") + count("cache_creation_input_tokens");
        self.journal.tokens.context = input + count("cache_read_input_tokens");
        if self.last_usage != id {
            self.last_usage = id.to_owned();
            let used = input + count("output_tokens");
            self.journal.tokens.used += used;
            let model = text(message, "model").unwrap_or_default().to_owned();
            *self.journal.models.entry(model).or_default() += used;
        }
    }

    fn claude_call(&mut self, item: &Value, at: At) {
        let (Some(id), Some(name)) = (text(item, "id"), text(item, "name")) else {
            return;
        };
        self.tools.insert(id.to_owned(), name.to_owned());
        let input = &item["input"];
        let call = match name {
            "Bash" | "PowerShell" => {
                let command = text(input, "command").unwrap_or_default().to_owned();
                self.journal.run(&command, &self.cwd, at);
                Call::Command { command, at }
            }
            "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => Call::Edit {
                path: text(input, "file_path")
                    .or_else(|| text(input, "notebook_path"))
                    .unwrap_or_default()
                    .to_owned(),
            },
            "AskUserQuestion" => Call::Question,
            "TaskCreate" => Call::Task(text(input, "subject").unwrap_or_default().to_owned()),
            "TaskUpdate" => {
                let task = number(&input["taskId"]).and_then(|id| self.tasks.get(&id));
                if let Some(step) = task.and_then(|at| self.journal.plan.get_mut(*at))
                    && let Some(progress) = progress(text(input, "status"))
                    && step.progress != progress
                {
                    (step.progress, step.at) = (progress, at);
                }
                return;
            }
            "TodoWrite" => {
                let todos = input["todos"].as_array().into_iter().flatten();
                let steps = todos.filter_map(|t| {
                    let text = text(t, "content")?.to_owned();
                    Some((text, progress(self::text(t, "status"))?))
                });
                self.journal.plan(steps, at);
                return;
            }
            _ => return,
        };
        self.calls.insert(id.to_owned(), call);
    }

    /// Counts what a tool answered.
    fn answered(&mut self, call: Option<&str>, output: &Value) {
        if let Some(tool) = call.and_then(|id| self.tools.remove(id)) {
            *self.journal.outputs.entry(tool).or_default() += tool_text(output).len() as u64;
        }
    }

    fn claude_result(&mut self, item: &Value, result: &Value, at: At) {
        self.answered(text(item, "tool_use_id"), &item["content"]);
        let Some(call) = text(item, "tool_use_id").and_then(|id| self.calls.remove(id)) else {
            return;
        };
        let failed = item["is_error"] == true;
        match call {
            Call::Edit { path } if !failed => {
                let created = text(result, "type") == Some("create");
                self.journal.touch(&self.cwd, &path, created, at);
            }
            Call::Edit { .. } => {}
            Call::Question => {
                for (question, answer) in result["answers"].as_object().into_iter().flatten() {
                    let Some(answer) = answer.as_str() else {
                        continue;
                    };
                    let text = clip(&format!("{question} → {answer}"), MAX_ASK / 4);
                    self.journal.decisions.push(Ask { text, at });
                    if self.journal.decisions.len() > MAX_DECISIONS {
                        self.journal.decisions.remove(0);
                    }
                }
            }
            Call::Task(subject) if !failed && self.journal.plan.len() < MAX_STEPS => {
                if let Some(id) = number(&result["task"]["id"]) {
                    self.tasks.insert(id, self.journal.plan.len());
                }
                self.journal.plan.push(Step {
                    text: clip(subject.trim(), MAX_STEP),
                    progress: Progress::Todo,
                    at,
                });
            }
            Call::Task(_) => {}
            Call::Command {
                command,
                at: started,
            } => {
                let edits = &result["bashEditDiff"];
                let mut seen = Vec::new();
                for (list, created) in [("createdFiles", true), ("changedFiles", false)] {
                    for path in edits[list].as_array().into_iter().flatten() {
                        if let Some(path) = path.as_str().or_else(|| text(path, "filePath"))
                            && !seen.contains(&path)
                        {
                            seen.push(path);
                            self.journal.touch(&self.cwd, path, created, at);
                        }
                    }
                }
                let ended = !result["interrupted"].as_bool().unwrap_or(false)
                    && result["backgroundTaskId"].is_null();
                let said = tool_text(&item["content"]);
                let hidden = !result["hiddenRunFailure"].is_null();
                let outcome = match (failed, ended) {
                    // Without an exit code it never ran: the user or a rule said no.
                    (true, _) if said.trim_start().starts_with("Exit code") => Outcome::Failed,
                    (true, _) | (_, false) => Outcome::Unclear,
                    _ if hidden => Outcome::Failed,
                    _ => Outcome::Passed,
                };
                self.finish(&command, (started, at), outcome, &said);
            }
        }
    }

    fn finish(
        &mut self,
        command: &str,
        (started, ended): (At, At),
        outcome: Outcome,
        output: &str,
    ) {
        let command = clip(command.trim(), 2000);
        let run = self
            .journal
            .commands
            .iter_mut()
            .rev()
            .find(|c| c.at == started && c.command == command && c.outcome == Outcome::Running);
        if let Some(run) = run {
            run.outcome = outcome;
            run.ended = ended;
            if outcome == Outcome::Failed {
                run.error = end_of(output, MAX_ERROR);
            }
        }
    }

    fn observe_codex(&mut self, line: &Value, at: At) {
        let payload = &line["payload"];
        match (text(line, "type"), text(payload, "type")) {
            (Some("session_meta"), _) => {
                if let Some(version) = text(payload, "cli_version") {
                    self.journal.version = version.into();
                }
                self.codex_cwd(payload);
            }
            (Some("turn_context"), _) => {
                self.codex_cwd(payload);
                if let Some(model) = text(payload, "model") {
                    self.model = model.to_owned();
                }
            }
            (Some("compacted"), _) => self.compacted(at),
            (Some("response_item"), Some("function_call" | "custom_tool_call")) => {
                if let (Some(id), Some(name)) = (text(payload, "call_id"), text(payload, "name")) {
                    self.tools.insert(id.to_owned(), name.to_owned());
                }
                if text(payload, "name") == Some("update_plan") {
                    let arguments = text(payload, "arguments").unwrap_or_default();
                    let plan: Value = serde_json::from_str(arguments).unwrap_or_default();
                    let steps = plan["plan"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|s| {
                            Some((text(s, "step")?.to_owned(), progress(text(s, "status"))?))
                        });
                    self.journal.plan(steps, at);
                }
            }
            (Some("response_item"), Some("function_call_output" | "custom_tool_call_output")) => {
                self.answered(text(payload, "call_id"), &payload["output"]);
            }
            (Some("event_msg"), Some(event)) => self.codex_event(event, payload, at),
            _ => {}
        }
    }

    fn codex_cwd(&mut self, payload: &Value) {
        if let Some(cwd) = text(payload, "cwd") {
            self.cwd = cwd.into();
        }
    }

    /// Codex tells of one compaction in more than one line.
    fn compacted(&mut self, at: At) {
        if self
            .journal
            .compactions
            .last()
            .is_none_or(|last| at > last + 5)
        {
            self.journal.compactions.push(at);
        }
    }

    fn codex_event(&mut self, event: &str, payload: &Value, at: At) {
        match event {
            "user_message" => self
                .journal
                .ask(text(payload, "message").unwrap_or_default(), at),
            "agent_message" => self
                .journal
                .say(text(payload, "message").unwrap_or_default()),
            "task_started" => self.journal.turn_started = at,
            "task_complete" | "turn_aborted" => {
                self.journal.turn_ended = at;
                self.journal
                    .say(text(payload, "last_agent_message").unwrap_or_default());
            }
            "context_compacted" => self.compacted(at),
            "token_count" => {
                let info = &payload["info"];
                let total = &info["total_token_usage"];
                let count = |of: &Value, key: &str| of[key].as_u64().unwrap_or(0);
                if !total.is_null() {
                    let before = self.journal.tokens.used;
                    self.journal.tokens = Tokens {
                        used: count(total, "total_tokens")
                            .saturating_sub(count(total, "cached_input_tokens")),
                        context: count(&info["last_token_usage"], "total_tokens"),
                        window: info["model_context_window"].as_u64(),
                    };
                    let used = self.journal.tokens.used.saturating_sub(before);
                    if used > 0 {
                        let model = self.model.clone();
                        *self.journal.models.entry(model).or_default() += used;
                    }
                }
            }
            "exec_command_begin" => {
                let command = codex_command(&payload["command"]);
                self.codex_cwd_of(payload, |me, cwd| me.journal.run(&command, cwd, at));
                if let Some(id) = text(payload, "call_id") {
                    self.calls.insert(id.into(), Call::Command { command, at });
                }
            }
            "exec_command_end" => self.codex_ran(payload, text(payload, "call_id"), at),
            "patch_apply_end" if payload["success"] != false => {
                self.codex_changed(&payload["changes"], at);
            }
            "item_started" | "item_completed" => {
                self.codex_item(&payload["item"], event == "item_completed", at);
            }
            _ => {}
        }
    }

    fn codex_cwd_of(&mut self, item: &Value, then: impl FnOnce(&mut Self, &Path)) {
        let cwd = text(item, "cwd").map_or_else(|| self.cwd.clone(), PathBuf::from);
        then(self, &cwd);
    }

    fn codex_item(&mut self, item: &Value, completed: bool, at: At) {
        // `CommandExecution` in the rollouts, `commandExecution` in the app server.
        let kind = text(item, "type").unwrap_or_default().to_ascii_lowercase();
        let said = || match text(item, "text") {
            Some(text) => text.to_owned(),
            None => tool_text(&item["content"]),
        };
        match (kind.as_str(), completed) {
            ("usermessage", true) => self.journal.ask(&said(), at),
            ("agentmessage", true) => self.journal.say(&said()),
            ("contextcompaction", true) => self.compacted(at),
            ("filechange", true)
                if !matches!(text(item, "status"), Some("failed" | "declined")) =>
            {
                self.codex_changed(&item["changes"], at);
            }
            ("commandexecution", false) => {
                let command = codex_command(&item["command"]);
                self.codex_cwd_of(item, |me, cwd| me.journal.run(&command, cwd, at));
                if let Some(id) = text(item, "id") {
                    self.calls.insert(id.into(), Call::Command { command, at });
                }
            }
            ("commandexecution", true) => self.codex_ran(item, text(item, "id"), at),
            _ => {}
        }
    }

    fn codex_ran(&mut self, item: &Value, id: Option<&str>, at: At) {
        let command = codex_command(&item["command"]);
        let started = match id.and_then(|id| self.calls.remove(id)) {
            Some(Call::Command { at, .. }) => at,
            _ => {
                self.codex_cwd_of(item, |me, cwd| me.journal.run(&command, cwd, at));
                at
            }
        };
        let code = either(item, "exit_code", "exitCode").as_i64();
        let outcome = match code {
            Some(0) => Outcome::Passed,
            Some(_) => Outcome::Failed,
            None => Outcome::Unclear,
        };
        let output = either(item, "aggregated_output", "aggregatedOutput");
        self.finish(
            &command,
            (started, at),
            outcome,
            output.as_str().unwrap_or_default(),
        );
    }

    /// A map from path to change, or a list of changes that carry their path.
    fn codex_changed(&mut self, changes: &Value, at: At) {
        let created = |change: &Value| {
            text(change, "type") == Some("add")
                || text(&change["kind"], "type") == Some("add")
                || !change["add"].is_null()
        };
        let cwd = self.cwd.clone();
        for (path, change) in changes.as_object().into_iter().flatten() {
            self.journal.touch(&cwd, path, created(change), at);
        }
        for change in changes.as_array().into_iter().flatten() {
            let path = text(change, "path").unwrap_or_default();
            self.journal.touch(&cwd, path, created(change), at);
        }
    }
}

/// Written by a person: not a tool, a hook, a summary or a command of Claude Code.
fn claude_human(line: &Value) -> bool {
    let first = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .find_map(|i| text(i, "text"))
            .unwrap_or_default()
            .to_owned(),
        _ => String::new(),
    };
    if line["isMeta"] == true || line["isCompactSummary"] == true {
        return false;
    }
    match text(&line["origin"], "kind") {
        Some(kind) => kind == "human",
        None => {
            let said = first(&line["message"]["content"]);
            !said.is_empty() && !said.starts_with(['<', '[']) && !said.starts_with("Caveat:")
        }
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

fn either<'a>(value: &'a Value, one: &str, other: &str) -> &'a Value {
    match &value[one] {
        Value::Null => &value[other],
        found => found,
    }
}

/// The text of a message or a tool result: a string or a list of parts.
/// How the agents name the state of a step. A deleted one has none.
fn progress(status: Option<&str>) -> Option<Progress> {
    match status? {
        "pending" => Some(Progress::Todo),
        "in_progress" => Some(Progress::Doing),
        "completed" => Some(Progress::Done),
        _ => None,
    }
}

/// `3` or `"3"`.
fn number(id: &Value) -> Option<String> {
    match id {
        Value::String(id) => Some(id.clone()),
        Value::Number(id) => Some(id.to_string()),
        _ => None,
    }
}

fn tool_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => {
            let parts: Vec<_> = parts.iter().filter_map(|p| text(p, "text")).collect();
            parts.join("\n")
        }
        _ => String::new(),
    }
}

/// `["bash", "-lc", "cargo test"]` or `cargo test`.
fn codex_command(command: &Value) -> String {
    match command {
        Value::String(s) => s.clone(),
        Value::Array(words) => {
            let words: Vec<&str> = words.iter().filter_map(Value::as_str).collect();
            match words.as_slice() {
                [_, flag, script] if flag.starts_with('-') && flag.ends_with('c') => {
                    (*script).to_owned()
                }
                words => words.join(" "),
            }
        }
        _ => String::new(),
    }
}

/// Without `.` and `..`, and through links when it exists, so two agents name a file alike.
pub fn normalize(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }
    // A deleted or new file: its folder may still tell.
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(parent) = std::fs::canonicalize(parent)
    {
        return parent.join(name);
    }
    path.components()
        .fold(PathBuf::new(), |mut out, part| match part {
            std::path::Component::CurDir => out,
            std::path::Component::ParentDir => {
                out.pop();
                out
            }
            part => {
                out.push(part);
                out
            }
        })
}

fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

fn end_of(text: &str, max: usize) -> String {
    let text = text.trim_end();
    let skip = text.chars().count().saturating_sub(max);
    text.chars()
        .skip(skip)
        .collect::<String>()
        .trim_start()
        .to_owned()
}

/// The parts of a command line whose success is proven when the whole of it ends with 0.
/// `cargo test | tail` ends with 0 whatever the tests do, and so does `cargo test; echo done`.
pub fn proven_parts(command: &str) -> Vec<String> {
    // The text of a here-document cannot be told from commands.
    if command.contains("<<") {
        return Vec::new();
    }
    let strict = command
        .split([';', '\n'])
        .map(str::trim)
        .any(|c| c.starts_with("set -") && c.contains("e") && !c.starts_with("set -o"));
    let pipefail = command.contains("pipefail");
    let mut sequences = split_outside_quotes(command, &[";", "\n"]);
    sequences.retain(|s| !s.trim().is_empty());
    if !strict {
        sequences = sequences.split_off(sequences.len().saturating_sub(1));
    }
    let mut proven = Vec::new();
    for sequence in sequences {
        if split_outside_quotes(&sequence, &["||"]).len() > 1 || sequence.trim().ends_with('&') {
            continue;
        }
        for step in split_outside_quotes(&sequence, &["&&"]) {
            let mut stages = split_outside_quotes(&step, &["|"]);
            if !pipefail {
                stages = stages.split_off(stages.len() - 1);
            }
            proven.extend(stages.iter().map(|s| s.trim().to_owned()));
        }
    }
    proven.retain(|p| !p.is_empty());
    proven
}

fn split_outside_quotes(text: &str, separators: &[&str]) -> Vec<String> {
    let (mut parts, mut part) = (Vec::new(), String::new());
    let (mut quote, mut rest) = (None, text);
    while let Some(c) = rest.chars().next() {
        if c == '\\' && quote != Some('\'') {
            let taken: String = rest.chars().take(2).collect();
            rest = &rest[taken.len()..];
            part.push_str(&taken);
            continue;
        }
        match quote {
            Some(open) if c == open => quote = None,
            None if c == '\'' || c == '"' => quote = Some(c),
            None => {
                if let Some(found) = separators.iter().find(|s| rest.starts_with(**s)) {
                    parts.push(std::mem::take(&mut part));
                    rest = &rest[found.len()..];
                    continue;
                }
            }
            Some(_) => {}
        }
        part.push(c);
        rest = &rest[c.len_utf8()..];
    }
    parts.push(part);
    parts
}

/// The transcript of `chat`, if the agent keeps one that can be read.
pub fn transcript(
    homes: &crate::resume::AgentHomes,
    agent: AgentKind,
    cwd: &Path,
    chat: &str,
) -> Option<PathBuf> {
    match agent {
        AgentKind::Claude => crate::resume::claude_transcript(homes, cwd, chat),
        AgentKind::Codex => crate::resume::codex_rollout(homes, chat),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    struct Chat(PathBuf);

    impl Chat {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("rulo-journal-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(std::fs::canonicalize(dir).unwrap())
        }

        fn write(&self, lines: &str) {
            let mut file = File::options()
                .create(true)
                .append(true)
                .open(self.0.join("chat.jsonl"))
                .unwrap();
            file.write_all(lines.as_bytes()).unwrap();
        }

        fn reader(&self, agent: AgentKind) -> Reader {
            Reader::new(agent, self.0.join("chat.jsonl"), self.0.clone())
        }
    }

    impl Drop for Chat {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn claude(kind: &str, second: u32, rest: Value) -> String {
        let mut line = serde_json::json!({
            "type": kind, "timestamp": format!("2026-12-25T10:00:{second:02}.120Z"),
            "version": "2.1.358",
        });
        line.as_object_mut()
            .unwrap()
            .extend(rest.as_object().unwrap().clone());
        format!("{line}\n")
    }

    fn call(second: u32, id: &str, name: &str, input: Value) -> String {
        let content =
            serde_json::json!([{ "type": "tool_use", "id": id, "name": name, "input": input }]);
        claude(
            "assistant",
            second,
            serde_json::json!({ "message": {
                "id": format!("msg_{id}"), "content": content,
                "usage": { "input_tokens": 10, "cache_read_input_tokens": 90, "output_tokens": 5 },
            }}),
        )
    }

    fn result(second: u32, id: &str, failed: bool, said: &str, extra: Value) -> String {
        let content = serde_json::json!([{
            "type": "tool_result", "tool_use_id": id, "is_error": failed, "content": said,
        }]);
        claude(
            "user",
            second,
            serde_json::json!({
                "message": { "content": content }, "toolUseResult": extra,
            }),
        )
    }

    #[test]
    fn plans_and_answers_are_kept() {
        use serde_json::json;
        let chat = Chat::new("plans");
        let options = json!({ "answers": { "Which store?": "SQLite" } });
        chat.write(&call(1, "q", "AskUserQuestion", json!({ "questions": [] })));
        chat.write(&result(2, "q", false, "answered", options));
        for (n, subject) in [(3, "Add the store"), (4, "Write the tests")] {
            let id = format!("t{n}");
            chat.write(&call(n, &id, "TaskCreate", json!({ "subject": subject })));
            let made = json!({ "task": { "id": n.to_string(), "subject": subject } });
            chat.write(&result(n, &id, false, "created", made));
        }
        let update = json!({ "taskId": "3", "status": "completed" });
        chat.write(&call(5, "u", "TaskUpdate", update));
        let mut reader = chat.reader(AgentKind::Claude);
        reader.read();
        let journal = reader.journal();
        assert_eq!(journal.decisions[0].text, "Which store? → SQLite");
        let plan: Vec<_> = journal
            .plan
            .iter()
            .map(|s| (&*s.text, s.progress))
            .collect();
        assert_eq!(
            plan,
            [
                ("Add the store", Progress::Done),
                ("Write the tests", Progress::Todo)
            ]
        );

        let todo = |status: &str| json!({ "todos": [{ "content": "Ship", "status": status }] });
        chat.write(&call(6, "w", "TodoWrite", todo("pending")));
        chat.write(&call(8, "x", "TodoWrite", todo("pending")));
        reader.read();
        let step = reader.journal().plan[0].clone();
        assert_eq!(
            (step.text.as_str(), step.progress),
            ("Ship", Progress::Todo)
        );
        chat.write(&call(9, "y", "TodoWrite", todo("completed")));
        reader.read();
        assert_eq!(reader.journal().plan.len(), 1);
        assert_eq!(reader.journal().plan[0].at, step.at + 3, "when it was done");
    }

    #[test]
    fn a_claude_chat_tells_what_was_asked_and_done() {
        use serde_json::json;
        let chat = Chat::new("claude");
        std::fs::write(chat.0.join("auth.rs"), "").unwrap();
        let human =
            json!({ "origin": { "kind": "human" }, "message": { "content": "Fix the login" } });
        chat.write(&claude("user", 1, human));
        for noise in [
            json!({ "isMeta": true, "message": { "content": "Caveat: hidden" } }),
            json!({ "isCompactSummary": true, "message": { "content": "This session is being continued" } }),
            json!({ "message": { "content": "<command-name>/clear</command-name>" } }),
            json!({ "origin": { "kind": "task-notification" }, "message": { "content": "done" } }),
        ] {
            chat.write(&claude("user", 2, noise));
        }
        chat.write(&call(3, "a", "Edit", json!({ "file_path": "./auth.rs" })));
        chat.write(&result(4, "a", false, "ok", json!({ "type": "update" })));
        chat.write(&call(5, "b", "Write", json!({ "file_path": "denied.rs" })));
        chat.write(&result(
            6,
            "b",
            true,
            "The user doesn't want to",
            json!("Error"),
        ));
        chat.write(&call(7, "c", "Bash", json!({ "command": "cargo test" })));

        let mut reader = chat.reader(AgentKind::Claude);
        assert!(reader.read());
        assert!(!reader.read(), "nothing new");
        let journal = reader.journal();
        assert_eq!(journal.objective(), Some("Fix the login"));
        assert_eq!(journal.asks.len(), 1);
        assert_eq!(
            journal.files.keys().collect::<Vec<_>>(),
            [&chat.0.join("auth.rs")]
        );
        assert_eq!(journal.commands[0].outcome, Outcome::Running);
        assert_eq!((journal.tokens.used, journal.tokens.context), (45, 100));
        assert_eq!(journal.models.values().sum::<u64>(), 45);
        assert_eq!((journal.outputs["Edit"], journal.outputs["Write"]), (2, 24));
        assert_eq!(journal.version, "2.1.358");

        // Half a line is left for the next time.
        let failed = result(
            9,
            "c",
            true,
            "Exit code 101\ntest login ... FAILED",
            json!("Error"),
        );
        let (half, rest) = failed.split_at(40);
        chat.write(half);
        reader.read();
        assert_eq!(reader.journal().commands[0].outcome, Outcome::Running);
        chat.write(rest);
        chat.write(&call(
            10,
            "d",
            "Bash",
            json!({ "command": "sed -i s/a/b/ new.rs" }),
        ));
        let edits =
            json!({ "bashEditDiff": { "createdFiles": ["new.rs"], "changedFiles": ["new.rs"] } });
        chat.write(&result(11, "d", false, "", edits));
        chat.write(&call(
            12,
            "e",
            "Bash",
            json!({ "command": "cargo test | tail" }),
        ));
        chat.write(&result(
            13,
            "e",
            false,
            "FAILED",
            json!({ "hiddenRunFailure": "tests" }),
        ));
        chat.write(&claude(
            "system",
            14,
            json!({ "subtype": "compact_boundary" }),
        ));
        chat.write(&claude("system", 15, json!({ "subtype": "turn_duration" })));
        reader.read();
        let journal = reader.journal();
        assert_eq!(
            journal
                .commands
                .iter()
                .map(|c| c.outcome)
                .collect::<Vec<_>>(),
            [Outcome::Failed, Outcome::Passed, Outcome::Failed]
        );
        assert!(journal.commands[0].error.ends_with("test login ... FAILED"));
        assert!(journal.files[&chat.0.join("new.rs")].created);
        assert_eq!(journal.compactions.len(), 1);
        assert_eq!(journal.turn_ended - journal.turn_started, 14);
    }

    #[test]
    fn a_codex_chat_tells_the_same() {
        use serde_json::json;
        let chat = Chat::new("codex");
        let line = |second: u32, kind: &str, payload: Value| {
            let at = format!("2026-12-25T10:00:{second:02}.120Z");
            format!(
                "{}\n",
                json!({ "timestamp": at, "type": kind, "payload": payload })
            )
        };
        let item = |second, item: Value| {
            line(
                second,
                "event_msg",
                json!({ "type": "item_completed", "item": item }),
            )
        };
        let meta = json!({ "id": "x", "cwd": chat.0, "cli_version": "0.180.0" });
        chat.write(&line(0, "session_meta", meta));
        chat.write(&line(0, "turn_context", json!({ "model": "gpt" })));
        let ask = json!([{ "type": "text", "text": "Add a cache" }]);
        chat.write(&item(1, json!({ "type": "UserMessage", "content": ask })));
        chat.write(&line(
            1,
            "event_msg",
            json!({ "type": "user_message", "message": "Add a cache" }),
        ));
        chat.write(&item(
            2,
            json!({ "type": "FileChange", "status": "completed",
            "changes": { "src/cache.rs": { "type": "add" } } }),
        ));
        chat.write(&item(
            3,
            json!({ "type": "fileChange", "status": "declined",
            "changes": [{ "path": "no.rs", "kind": { "type": "add" } }] }),
        ));
        chat.write(&item(
            4,
            json!({ "type": "CommandExecution", "exit_code": 1,
            "command": ["/bin/zsh", "-lc", "cargo test"], "aggregated_output": "1 failed" }),
        ));
        chat.write(&line(
            5,
            "event_msg",
            json!({ "type": "exec_command_end", "call_id": "z",
            "command": ["ls"], "exit_code": 0 }),
        ));
        chat.write(&line(
            6,
            "event_msg",
            json!({ "type": "token_count", "info": {
            "total_token_usage": { "total_tokens": 900, "cached_input_tokens": 600 },
            "last_token_usage": { "total_tokens": 450 }, "model_context_window": 258400 } }),
        ));
        chat.write(&line(
            6,
            "response_item",
            json!({ "type": "custom_tool_call", "call_id": "o", "name": "exec" }),
        ));
        chat.write(&line(
            6,
            "response_item",
            json!({ "type": "custom_tool_call_output", "call_id": "o",
            "output": [{ "type": "input_text", "text": "12345" }] }),
        ));
        chat.write(&line(7, "compacted", json!({ "message": "" })));
        chat.write(&item(8, json!({ "type": "ContextCompaction", "id": "c" })));
        chat.write(&line(
            9,
            "event_msg",
            json!({ "type": "task_complete", "last_agent_message": "Done." }),
        ));

        let mut reader = chat.reader(AgentKind::Codex);
        reader.read();
        let journal = reader.journal();
        assert_eq!(journal.asks.len(), 1);
        assert_eq!(journal.objective(), Some("Add a cache"));
        assert_eq!(journal.models, BTreeMap::from([("gpt".to_owned(), 300)]));
        assert_eq!(journal.outputs, BTreeMap::from([("exec".to_owned(), 5)]));
        let file = &journal.files[&chat.0.join("src/cache.rs")];
        assert!(file.created);
        assert_eq!(journal.files.len(), 1);
        let ran: Vec<_> = journal
            .commands
            .iter()
            .map(|c| (&*c.command, c.outcome))
            .collect();
        assert_eq!(
            ran,
            [("cargo test", Outcome::Failed), ("ls", Outcome::Passed)]
        );
        let tokens = Tokens {
            used: 300,
            context: 450,
            window: Some(258_400),
        };
        assert_eq!(journal.tokens, tokens);
        assert_eq!(journal.compactions.len(), 1, "one compaction, told twice");
        assert_eq!(journal.last_message, "Done.");
    }

    #[test]
    fn a_long_chat_keeps_its_objective_and_its_end() {
        use serde_json::json;
        let (chat, small) = (Chat::new("long"), 256 * 1024);
        let ask = |text: &str| {
            claude(
                "user",
                1,
                json!({ "origin": { "kind": "human" }, "message": { "content": text } }),
            )
        };
        chat.write(&ask("The objective"));
        let filler = claude("progress", 1, json!({ "data": "x".repeat(64 * 1024) }));
        chat.write(&filler.repeat(((HEAD + small) / filler.len() as u64) as usize + 20));
        chat.write(&ask("The end"));
        let mut reader = chat.reader(AgentKind::Claude);
        reader.tail = small;
        reader.read();
        let asks: Vec<_> = reader.journal().asks.iter().map(|a| &*a.text).collect();
        assert_eq!(asks, ["The objective", "The end"]);
        assert!(reader.journal().partial);
        // Written again from the start, it is another chat.
        std::fs::write(chat.0.join("chat.jsonl"), ask("Another")).unwrap();
        reader.read();
        assert_eq!(reader.journal().objective(), Some("Another"));
        assert!(!reader.journal().partial);
    }

    #[test]
    fn an_exit_code_only_proves_what_it_covers() {
        let proven = |command: &str| proven_parts(command).join(" + ");
        assert_eq!(proven("cargo test"), "cargo test");
        assert_eq!(proven("cd app && npm test"), "cd app + npm test");
        assert_eq!(proven("cargo test 2>&1 | tail -5"), "tail -5");
        assert_eq!(proven("cargo test; echo done"), "echo done");
        assert_eq!(proven("cargo test || true"), "");
        assert_eq!(proven("cargo test &"), "");
        assert_eq!(
            proven("set -o pipefail; cargo test | tail"),
            "cargo test + tail"
        );
        assert_eq!(
            proven("set -e\ncargo test\necho ok"),
            "set -e + cargo test + echo ok"
        );
        assert_eq!(
            proven("grep 'a|b;c' x && cargo test"),
            "grep 'a|b;c' x + cargo test"
        );
        assert_eq!(proven("sh <<'E'\ncargo test\nE"), "");
    }
}
