use crate::config::{self, HostShelf, Model};
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use reqwest::blocking::{Client, RequestBuilder, Response};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashSet;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Parser)]
#[command(
    name = "ollama-shelf",
    about = "Curate and operate a host-specific Ollama model shelf"
)]
struct Cli {
    #[arg(long, global = true, value_name = "FILE", help = "Shelf YAML file")]
    config: Option<PathBuf>,
    #[arg(long, global = true, help = "Hostname profile to use")]
    hostname: Option<String>,
    #[command(subcommand)]
    command: Action,
}

#[derive(Debug, Subcommand)]
enum Action {
    /// Show, create, or edit the configuration file.
    Config {
        #[command(subcommand)]
        command: Option<ConfigAction>,
    },
    /// List one shelf or all configured shelves.
    List {
        #[arg(default_value = "all")]
        shelf: String,
    },
    /// Pull missing shelf models.
    Pull {
        #[arg(default_value = "core")]
        shelf: String,
    },
    /// Show model and blob-store sizes.
    Size,
    /// Remove local models outside the shelf.
    Gc {
        #[arg(short, long)]
        yes: bool,
    },
    /// Benchmark a model, a shelf, or all configured models.
    Bench { target: String },
    /// Choose a model for a task.
    Which {
        #[arg(required = true, num_args = 1..)]
        task: Vec<String>,
    },
}

#[derive(Clone, Copy, Debug, Subcommand)]
enum ConfigAction {
    /// Show the configuration file's location and contents (the default).
    Print,
    /// Create a starter configuration, if there is none.
    Init,
    /// Edit the configuration file with $VISUAL, $EDITOR, vim, or vi.
    Edit,
}

pub fn run() -> Result<()> {
    let cli = Cli::parse();
    let config = match cli.config {
        Some(path) => path,
        None => config::configured_path()?,
    };
    let hostname = match cli.hostname {
        Some(hostname) => hostname,
        None => hostname::get()
            .context("get hostname")?
            .to_string_lossy()
            .into_owned(),
    };
    execute(cli.command, &config, &hostname)
}

fn execute(action: Action, path: &Path, hostname: &str) -> Result<()> {
    // Before loading, so that a broken configuration can still be shown and
    // fixed.
    if let Action::Config { command } = action {
        return configure(command.unwrap_or(ConfigAction::Print), path, hostname);
    }
    ensure(path, hostname)?;
    let shelf = config::load(path, hostname)?;
    match action {
        Action::Config { .. } => unreachable!(),
        Action::List { shelf: requested } => list(&shelf, &requested),
        Action::Pull { shelf: requested } => pull(&shelf, &requested),
        Action::Size => size(&shelf),
        Action::Gc { yes } => gc(&shelf, yes),
        Action::Bench { target } => bench(&shelf, &target),
        Action::Which { task } => which(&shelf, &task.join(" ")),
    }
}

fn ensure(path: &Path, hostname: &str) -> Result<()> {
    if config::ensure(path, hostname)? {
        eprintln!("created default configuration: {}", path.display());
    }
    Ok(())
}

fn configure(command: ConfigAction, path: &Path, hostname: &str) -> Result<()> {
    match command {
        ConfigAction::Init => {
            config::initialize(path, hostname)?;
            println!("created {}", path.display());
        }
        // Like any other command, these create a missing configuration first.
        ConfigAction::Print => {
            ensure(path, hostname)?;
            tools_common::config::print(path)?;
        }
        ConfigAction::Edit => {
            ensure(path, hostname)?;
            tools_common::editor::edit(path)?;
        }
    }
    Ok(())
}

fn list(shelf: &HostShelf, requested: &str) -> Result<()> {
    if requested == "all" {
        for (index, (name, models)) in shelf.shelves.iter().enumerate() {
            if index > 0 {
                println!();
            }
            print_models(&name.to_uppercase(), models);
        }
    } else {
        print_models(
            &requested.to_uppercase(),
            shelf
                .shelves
                .get(requested)
                .with_context(|| format!("shelf {requested:?} is not configured"))?,
        );
    }
    Ok(())
}

fn print_models(title: &str, models: &[Model]) {
    println!("== {title} ==");
    println!("{:<22} | {:<10} | PURPOSE", "MODEL", "SLOT");
    println!("{:-<22}-+-{:-<10}-+-{:-<32}", "", "", "");
    for model in models {
        println!(
            "{:<22} | {:<10} | {}",
            model.name, model.slot, model.purpose
        );
    }
}

fn pull(shelf: &HostShelf, requested: &str) -> Result<()> {
    let ollama = Ollama::new(shelf)?;
    let present = ollama.models()?;
    for model in shelf.models(requested)? {
        if present
            .iter()
            .any(|installed| same_model(&installed.name, &model.name))
        {
            println!("have   {}", model.name);
        } else {
            println!("pull   {}", model.name);
            ollama
                .pull(&model.name)
                .with_context(|| format!("pull {}", model.name))?;
        }
    }
    Ok(())
}

fn size(shelf: &HostShelf) -> Result<()> {
    let mut models = Ollama::new(shelf)?.models()?;
    models.sort_by(|a, b| a.name.cmp(&b.name));
    println!("model sizes (as reported by {}):", shelf.ollama_host_url);
    let width = models
        .iter()
        .map(|model| model.name.len())
        .max()
        .unwrap_or(0)
        .max("total".len());
    println!("{:<width$}  SIZE", "NAME");
    for model in &models {
        println!("{:<width$}  {}", model.name, human_bytes(model.size));
    }
    let total = models.iter().map(|model| model.size).sum();
    println!("{:<width$}  {}", "total", human_bytes(total));
    let blobs = Path::new(&shelf.models_path).join("blobs");
    match directory_size(&blobs) {
        Ok(bytes) => println!("\nactual blob store on disk: {}", human_bytes(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).with_context(|| format!("measure {:?}", blobs)),
    }
    Ok(())
}

/// A model name with Ollama's implied `:latest` tag made explicit, so that
/// `nomic-embed-text` and `nomic-embed-text:latest` compare equal. The tag is
/// whatever follows a `:` in the last path segment, which keeps a registry
/// port (`host:5000/model`) from being read as one.
fn canonical_name(name: &str) -> String {
    let last_segment = name.rsplit('/').next().unwrap_or(name);
    if last_segment.contains(':') {
        name.to_owned()
    } else {
        format!("{name}:latest")
    }
}

fn same_model(a: &str, b: &str) -> bool {
    canonical_name(a) == canonical_name(b)
}

fn gc(shelf: &HostShelf, yes: bool) -> Result<()> {
    let keep: HashSet<_> = shelf
        .all_models()
        .iter()
        .map(|model| canonical_name(&model.name))
        .collect();
    let ollama = Ollama::new(shelf)?;
    let mut orphans: Vec<_> = ollama
        .models()?
        .into_iter()
        .map(|model| model.name)
        .filter(|name| !keep.contains(&canonical_name(name)))
        .collect();
    orphans.sort();
    println!(
        "Models on {} not on your curated shelf:",
        shelf.ollama_host_url
    );
    if orphans.is_empty() {
        println!("  (none -- shelf is clean)");
        return Ok(());
    }
    for model in &orphans {
        println!("  {model}");
    }
    if !yes {
        print!("\nRemove all of the above? [y/N] ");
        io::stdout().flush()?;
        let mut answer = String::new();
        io::stdin().lock().read_line(&mut answer)?;
        if !matches!(answer.trim(), "y" | "Y") {
            println!("nothing removed");
            return Ok(());
        }
    }
    for model in orphans {
        ollama
            .delete(&model)
            .with_context(|| format!("remove {model}"))?;
    }
    Ok(())
}

fn which(shelf: &HostShelf, task: &str) -> Result<()> {
    let slot = route_slot(&task.to_lowercase());
    if let Some(model) = shelf
        .all_models()
        .into_iter()
        .find(|model| model.slot.trim_end_matches('+') == slot)
    {
        println!("{} -> {}", model.slot, model.name);
        Ok(())
    } else {
        bail!("task maps to slot {slot:?}, but that slot is not configured")
    }
}

fn route_slot(task: &str) -> &'static str {
    let rules: &[(&str, &[&str])] = &[
        ("embedder", &["embed", "similarity", "vector", "semantic"]),
        (
            "coder",
            &[
                "refactor",
                "write a",
                "implement",
                "fix the bug",
                "debug",
                "code",
                "function",
                "regex",
            ],
        ),
        (
            "tiny",
            &[
                "classif",
                "route",
                "yes or no",
                "label",
                "one word",
                "autocomplete",
            ],
        ),
        (
            "reasoner",
            &[
                "reason",
                "prove",
                "step by step",
                "think through",
                "math",
                "puzzle",
            ],
        ),
        (
            "workhorse",
            &["summar", "rag", "answer from", "tool", "chat", "explain"],
        ),
    ];
    rules
        .iter()
        .find(|(_, words)| words.iter().any(|word| task.contains(word)))
        .map_or("workhorse", |(slot, _)| slot)
}

/// A client for the Ollama HTTP API at the shelf's `ollama_host_url`, which
/// may be this machine or a remote server.
struct Ollama {
    client: Client,
    base_url: String,
}

#[derive(Deserialize)]
struct Tags {
    #[serde(default)]
    models: Vec<Installed>,
}

#[derive(Deserialize)]
struct Installed {
    name: String,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize)]
struct Progress {
    #[serde(default)]
    status: String,
    #[serde(default)]
    error: Option<String>,
}

impl Ollama {
    fn new(shelf: &HostShelf) -> Result<Self> {
        // No overall timeout: pulls of large models can take a long time.
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(None)
            .build()?;
        Ok(Self {
            client,
            base_url: shelf.ollama_host_url.trim_end_matches('/').to_owned(),
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    fn send(&self, request: RequestBuilder) -> Result<Response> {
        let response = request
            .send()
            .with_context(|| format!("connect to Ollama at {}", self.base_url))?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let body = response.text().unwrap_or_default();
        match serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|value| value.get("error")?.as_str().map(str::to_owned))
        {
            Some(message) => bail!("{message}"),
            None => bail!("Ollama returned {status}: {}", body.trim()),
        }
    }

    fn models(&self) -> Result<Vec<Installed>> {
        let response = self
            .send(
                self.client
                    .get(self.url("/api/tags"))
                    .timeout(Duration::from_secs(30)),
            )
            .context("list models")?;
        Ok(response.json::<Tags>().context("list models")?.models)
    }

    fn pull(&self, model: &str) -> Result<()> {
        let response = self.send(
            self.client
                .post(self.url("/api/pull"))
                .json(&json!({"model": model, "stream": true})),
        )?;
        let mut last = String::new();
        for line in BufReader::new(response).lines() {
            let line = line.context("read pull progress")?;
            if line.trim().is_empty() {
                continue;
            }
            let progress: Progress = serde_json::from_str(&line).context("parse pull progress")?;
            if let Some(error) = progress.error {
                bail!("{error}");
            }
            if !progress.status.is_empty() && progress.status != last {
                println!("       {}", progress.status);
                last = progress.status;
            }
        }
        Ok(())
    }

    /// Whether `model` can generate text. Embedding-only models can't, and
    /// `/api/generate` rejects them. A server that doesn't report
    /// capabilities is assumed to support generation.
    fn generates_text(&self, model: &str) -> Result<bool> {
        #[derive(Deserialize)]
        struct Show {
            capabilities: Option<Vec<String>>,
        }
        let show: Show = self
            .send(
                self.client
                    .post(self.url("/api/show"))
                    .json(&json!({"model": model}))
                    .timeout(Duration::from_secs(30)),
            )?
            .json()
            .with_context(|| format!("read {model}'s details"))?;
        Ok(show
            .capabilities
            .is_none_or(|capabilities| capabilities.iter().any(|c| c == "completion")))
    }

    fn delete(&self, model: &str) -> Result<()> {
        self.send(
            self.client
                .delete(self.url("/api/delete"))
                .json(&json!({"model": model}))
                .timeout(Duration::from_secs(60)),
        )?;
        Ok(())
    }
}

#[derive(Deserialize)]
struct BenchmarkResponse {
    eval_count: u64,
    eval_duration: u64,
    prompt_eval_count: u64,
    prompt_eval_duration: u64,
    load_duration: u64,
}

fn bench(shelf: &HostShelf, target: &str) -> Result<()> {
    println!(
        "{:<22} {:<18} {:<20} TTFT MS",
        "MODEL", "GEN TOK/S", "PROMPT TOK/S"
    );
    let ollama = Ollama::new(shelf)?;
    let mut failures = 0;
    for model in shelf.benchmark_targets(target)? {
        if let Err(error) = benchmark_one(&ollama, &model) {
            println!("{model:<22} ERROR: {error:#}");
            failures += 1;
        }
    }
    if failures > 0 {
        bail!("{failures} benchmark(s) failed");
    }
    Ok(())
}

fn benchmark_one(ollama: &Ollama, model: &str) -> Result<()> {
    if !ollama.generates_text(model)? {
        println!("{model:<22} skipped: does not generate text (embedding model)");
        return Ok(());
    }
    let request = ollama
        .client
        .post(ollama.url("/api/generate"))
        .timeout(Duration::from_secs(180))
        .json(&json!({"model": model, "prompt": "List five uses for a hash set.", "stream": false, "options": {"num_predict": 120, "temperature": 0}}));
    let data: BenchmarkResponse = ollama.send(request)?.json()?;
    if data.eval_duration == 0 || data.prompt_eval_duration == 0 {
        bail!("benchmark {model}: Ollama returned zero timing duration");
    }
    let generated = data.eval_count as f64 / (data.eval_duration as f64 / 1e9);
    let prompt = data.prompt_eval_count as f64 / (data.prompt_eval_duration as f64 / 1e9);
    let ttft = (data.load_duration + data.prompt_eval_duration) as f64 / 1e6;
    println!(
        "{model:<22} gen {generated:6.1} tok/s   prompt {prompt:8.1} tok/s   TTFT {ttft:6.0} ms"
    );
    Ok(())
}

fn directory_size(path: &Path) -> io::Result<u64> {
    let mut total = 0;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let metadata = entry.metadata()?;
        if metadata.is_dir() {
            total += directory_size(&entry.path())?;
        } else if metadata.is_file() {
            total += metadata.len();
        }
    }
    Ok(total)
}

fn human_bytes(bytes: u64) -> String {
    let units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut size = bytes as f64;
    let mut index = 0;
    while size >= 1024.0 && index < units.len() - 1 {
        size /= 1024.0;
        index += 1;
    }
    if index == 0 {
        format!("{bytes} B")
    } else {
        format!("{size:.1} {}", units[index])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_tasks() {
        for (task, expected) in [
            ("summarize a PDF", "workhorse"),
            ("implement a function", "coder"),
            ("vector similarity", "embedder"),
            ("prove this", "reasoner"),
            ("one word label", "tiny"),
        ] {
            assert_eq!(route_slot(&task.to_lowercase()), expected);
        }
    }

    #[test]
    fn routes_unmatched_tasks_to_workhorse() {
        assert_eq!(route_slot("plan a birthday party"), "workhorse");
        assert_eq!(route_slot(""), "workhorse");
    }

    #[test]
    fn earlier_rules_win() {
        // "embed" (embedder) is checked before "code" (coder).
        assert_eq!(route_slot("embed this code"), "embedder");
        // "debug" (coder) is checked before "reason" (reasoner).
        assert_eq!(route_slot("reason about how to debug"), "coder");
    }

    #[test]
    fn untagged_names_mean_latest() {
        assert_eq!(
            canonical_name("nomic-embed-text"),
            "nomic-embed-text:latest"
        );
        assert_eq!(canonical_name("llama3.1:8b"), "llama3.1:8b");
        assert_eq!(canonical_name("ns/model"), "ns/model:latest");
        assert_eq!(
            canonical_name("registry:5000/ns/model"),
            "registry:5000/ns/model:latest"
        );
        assert_eq!(
            canonical_name("registry:5000/ns/model:q4"),
            "registry:5000/ns/model:q4"
        );
        assert!(same_model("nomic-embed-text", "nomic-embed-text:latest"));
        assert!(!same_model("llama3.2", "llama3.2:3b"));
    }

    #[test]
    fn formats_bytes() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(500), "500 B");
        assert_eq!(human_bytes(1023), "1023 B");
        assert_eq!(human_bytes(1024), "1.0 KiB");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(human_bytes(5 * 1024 * 1024), "5.0 MiB");
        assert_eq!(human_bytes(3 << 30), "3.0 GiB");
        assert_eq!(human_bytes(1 << 40), "1.0 TiB");
        assert_eq!(human_bytes(1 << 50), "1024.0 TiB");
    }

    #[test]
    fn measures_nested_directories() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), [0u8; 100]).unwrap();
        fs::create_dir_all(dir.path().join("sub/deeper")).unwrap();
        fs::write(dir.path().join("sub/b"), [0u8; 20]).unwrap();
        fs::write(dir.path().join("sub/deeper/c"), [0u8; 3]).unwrap();
        assert_eq!(directory_size(dir.path()).unwrap(), 123);
    }

    #[test]
    fn missing_directory_is_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let error = directory_size(&dir.path().join("missing")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    fn shelf(models: &[(&str, &str)]) -> HostShelf {
        HostShelf {
            hostname: "x".into(),
            ollama_host_url: String::new(),
            models_path: String::new(),
            shelves: [(
                "core".to_owned(),
                models
                    .iter()
                    .map(|(name, slot)| Model {
                        name: (*name).into(),
                        slot: (*slot).into(),
                        purpose: String::new(),
                    })
                    .collect(),
            )]
            .into(),
        }
    }

    #[test]
    fn which_matches_upgraded_slots() {
        assert!(which(&shelf(&[("big-coder", "coder+")]), "write a function").is_ok());
    }

    #[test]
    fn which_reports_missing_slot() {
        let error = which(&shelf(&[("tiny", "tiny")]), "prove it").unwrap_err();
        assert_eq!(
            error.to_string(),
            "task maps to slot \"reasoner\", but that slot is not configured"
        );
    }

    #[test]
    fn list_rejects_unknown_shelf() {
        let error = list(&shelf(&[("a", "tiny")]), "nope").unwrap_err();
        assert_eq!(error.to_string(), "shelf \"nope\" is not configured");
    }
}
