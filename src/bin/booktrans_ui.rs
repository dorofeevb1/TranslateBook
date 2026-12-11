//! Local web UI for `booktrans`.
//!
//! Serves a small page on `127.0.0.1`, lists the book files in a folder, and
//! translates the selected ones one after another in a single worker thread.
//! Only the standard library is used for HTTP, so the binary adds no dependency
//! to the crate.

#![forbid(unsafe_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use booktrans::chunk::Budget;
use booktrans::config::{Config, ConfigBuilder};
use booktrans::glossary::Glossary;
use booktrans::model::OutputFormat;
use booktrans::translator::{EchoTranslator, OpenAiCompatTranslator, OpenAiConfig, Translator};
use booktrans::ui::{Job, JobState, list_books, progress_for};
use serde::{Deserialize, Serialize};

/// Address the page is served on.
const BIND_ADDRESS: &str = "127.0.0.1:7878";

/// Upper bound for a request body, so a stray client cannot exhaust memory.
const MAX_BODY_BYTES: usize = 1 << 20;

/// Options taken from the page and applied to every job of a batch.
#[derive(Debug, Clone, Deserialize)]
struct StartRequest {
    /// Files to translate, in the order they should run.
    files: Vec<String>,
    /// Folder for the translated books.
    output_dir: String,
    /// Model name sent to the API.
    model: String,
    /// OpenAI-compatible base URL.
    base_url: String,
    /// Requests in flight per book.
    concurrency: usize,
    /// Characters per request.
    chunk_chars: usize,
    /// Optional `reasoning_effort` value.
    reasoning_effort: Option<String>,
    /// Optional glossary path.
    glossary: Option<String>,
    /// Translate code blocks too.
    #[serde(default)]
    translate_code: bool,
    /// Drop cover, title page, and table of contents.
    #[serde(default)]
    skip_frontmatter: bool,
    /// Use the offline echo backend.
    #[serde(default)]
    dry_run: bool,
}

/// State shared between the HTTP handlers and the worker thread.
struct Server {
    queue: Mutex<Vec<Job>>,
    log: Mutex<Vec<String>>,
    sender: Sender<StartRequest>,
    default_dir: String,
    output_dir: String,
}

/// What `/api/status` returns for one job.
#[derive(Debug, Serialize)]
struct JobStatus {
    id: usize,
    name: String,
    input: String,
    output: String,
    state: JobState,
    message: String,
    done: usize,
    total: usize,
}

/// Answer of `/api/status`.
#[derive(Debug, Serialize)]
struct Status {
    jobs: Vec<JobStatus>,
    running: bool,
    key_set: bool,
    log: Vec<String>,
}

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut bind = BIND_ADDRESS.to_owned();
    let mut default_dir = default_dir().display().to_string();
    let mut output_dir = home().join("Books").join("ru").display().to_string();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => {
                if let Some(port) = args.next() {
                    bind = format!("127.0.0.1:{port}");
                }
            }
            "--dir" => {
                if let Some(dir) = args.next() {
                    default_dir = dir;
                }
            }
            "--output-dir" => {
                if let Some(dir) = args.next() {
                    output_dir = dir;
                }
            }
            _ => {}
        }
    }

    std::fs::create_dir_all(&output_dir)?;
    let (sender, receiver) = mpsc::channel::<StartRequest>();
    let server = Arc::new(Server {
        queue: Mutex::new(Vec::new()),
        log: Mutex::new(vec![format!("server listening on {bind}")]),
        sender,
        default_dir,
        output_dir: output_dir.clone(),
    });

    spawn_worker(Arc::clone(&server), receiver);

    let listener = TcpListener::bind(&bind)?;
    println!("booktrans ui: http://{bind}");
    println!("output folder: {output_dir}");
    open_browser(&bind);

    for stream in listener.incoming().flatten() {
        let server = Arc::clone(&server);
        std::thread::spawn(move || {
            if let Err(error) = handle(stream, &server) {
                eprintln!("request failed: {error}");
            }
        });
    }
    Ok(())
}

/// Runs queued batches one after another on a single thread.
fn spawn_worker(server: Arc<Server>, receiver: mpsc::Receiver<StartRequest>) {
    std::thread::spawn(move || {
        for request in receiver {
            for job in server
                .queue
                .lock()
                .map(|queue| queue.clone())
                .unwrap_or_default()
            {
                set_state(&server, job.id, JobState::Running, String::new());
                let started = std::time::Instant::now();
                match translate(&request, &job) {
                    Ok(note) => {
                        let message = format!("{note} ({:.0}s)", started.elapsed().as_secs_f64());
                        set_state(&server, job.id, JobState::Done, message);
                    }
                    Err(error) => set_state(&server, job.id, JobState::Failed, error),
                }
            }
        }
    });
}

/// Builds a configuration and translates one job.
fn translate(request: &StartRequest, job: &Job) -> Result<String, String> {
    let translator = build_translator(request)?;
    let config = build_config(request, job)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("runtime: {error}"))?;

    if booktrans::ui::is_epub(&config.input) && booktrans::ui::is_epub(&config.output) {
        let summary = runtime
            .block_on(booktrans::epubtrans::run(&config, translator.as_ref()))
            .map_err(|error| describe(&error))?;
        Ok(format!(
            "{} blocks, {} labels, {} images",
            summary.blocks_translated, summary.labels_translated, summary.images
        ))
    } else {
        let summary = runtime
            .block_on(booktrans::pipeline::run(&config, translator.as_ref()))
            .map_err(|error| describe(&error))?;
        Ok(format!(
            "{} chunks, {} → {} chars",
            summary.chunks_total, summary.source_chars, summary.translated_chars
        ))
    }
}

/// Turns an error and its sources into one line for the page.
fn describe(error: &booktrans::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// Builds the translator selected by the request.
fn build_translator(request: &StartRequest) -> Result<Box<dyn Translator>, String> {
    if request.dry_run {
        return Ok(Box::new(EchoTranslator));
    }
    let key = std::env::var("BOOKTRANS_API_KEY")
        .or_else(|_| std::env::var("OPENAI_API_KEY"))
        .map_err(|_| "BOOKTRANS_API_KEY is not set in the server environment".to_owned())?;
    let config = OpenAiConfig::new(&request.base_url, &request.model, key)
        .with_temperature(0.0)
        .with_max_retries(6)
        .with_reasoning_effort(request.reasoning_effort.clone());
    let translator =
        OpenAiCompatTranslator::new(config).map_err(|error| format!("bad base url: {error}"))?;
    Ok(Box::new(translator))
}

/// Turns the request plus one job into a validated configuration.
fn build_config(request: &StartRequest, job: &Job) -> Result<Config, String> {
    let budget = Budget::new(request.chunk_chars).map_err(|error| error.to_string())?;
    let concurrency = NonZeroUsize::new(request.concurrency)
        .ok_or_else(|| "--concurrency must be at least 1".to_owned())?;
    let glossary = match request.glossary.as_deref() {
        None | Some("") => Glossary::default(),
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|error| format!("failed to read glossary {path}: {error}"))?;
            Glossary::parse(&text).map_err(|error| format!("bad glossary {path}: {error}"))?
        }
    };

    let mut builder = ConfigBuilder::new()
        .input(job.input.clone())
        .output(job.output.clone())
        .source_language("en".to_owned())
        .target_language("ru".to_owned())
        .model(request.model.clone())
        .base_url(request.base_url.clone())
        .concurrency(concurrency)
        .chunk_budget(budget)
        .max_retries(6)
        .request_pause(Duration::ZERO)
        .resume(true)
        .glossary(glossary)
        .output_format(OutputFormat::Markdown)
        .translate_code(request.translate_code)
        .skip_frontmatter(request.skip_frontmatter);

    builder = builder.state_path(state_path(&job.output));
    builder.build().map_err(|error| describe(&error))
}

/// Progress file next to the translated book.
fn state_path(output: &Path) -> PathBuf {
    let mut name = output.as_os_str().to_os_string();
    name.push(".state.json");
    PathBuf::from(name)
}

/// Updates one job and appends a line to the server log.
fn set_state(server: &Server, id: usize, state: JobState, message: String) {
    if let Ok(mut queue) = server.queue.lock()
        && let Some(job) = queue.iter_mut().find(|job| job.id == id)
    {
        job.state = state;
        job.message = message.clone();
        let name = job
            .input
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        push_log(server, format!("{name}: {state:?} {message}"));
    }
}

/// Appends one line to the log, keeping the last 200 lines.
fn push_log(server: &Server, line: String) {
    if let Ok(mut log) = server.log.lock() {
        log.push(line);
        if log.len() > 200 {
            log.remove(0);
        }
    }
}

/// Reads one HTTP request and answers it.
fn handle(mut stream: TcpStream, server: &Server) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_owned();
    let target = parts.next().unwrap_or("/").to_owned();

    let mut length = 0_usize;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 {
            break;
        }
        if header == "\r\n" || header == "\n" {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0).min(MAX_BODY_BYTES);
        }
    }
    let mut body = vec![0_u8; length];
    reader.read_exact(&mut body)?;

    let (status, content_type, payload) = route(&method, &target, &body, server);
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        payload.len()
    )?;
    stream.write_all(payload.as_bytes())?;
    stream.flush()
}

/// Dispatches one request to its handler.
fn route(method: &str, target: &str, body: &[u8], server: &Server) -> (String, String, String) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    match (method, path) {
        ("GET", "/") => (
            "200 OK".to_owned(),
            "text/html; charset=utf-8".to_owned(),
            PAGE.to_owned(),
        ),
        ("GET", "/api/files") => files_response(query),
        ("POST", "/api/start") => start_response(body, server),
        ("GET", "/api/status") => status_response(server),
        ("POST", "/api/clear") => clear_response(server),
        _ => (
            "404 Not Found".to_owned(),
            "application/json".to_owned(),
            "{\"error\":\"not found\"}".to_owned(),
        ),
    }
}

/// `GET /api/files?dir=...`
fn files_response(query: &str) -> (String, String, String) {
    let dir = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("dir="))
        .map(percent_decode)
        .map_or_else(|| default_dir().display().to_string(), |value| value);
    match list_books(Path::new(&dir), 2) {
        Ok(books) => {
            let payload = serde_json::json!({"dir": dir, "books": books});
            (
                "200 OK".to_owned(),
                "application/json".to_owned(),
                payload.to_string(),
            )
        }
        Err(error) => (
            "400 Bad Request".to_owned(),
            "application/json".to_owned(),
            serde_json::json!({"error": format!("cannot read {dir}: {error}")}).to_string(),
        ),
    }
}

/// `POST /api/start`
fn start_response(body: &[u8], server: &Server) -> (String, String, String) {
    let Ok(request) = serde_json::from_slice::<StartRequest>(body) else {
        return (
            "400 Bad Request".to_owned(),
            "application/json".to_owned(),
            "{\"error\":\"invalid json\"}".to_owned(),
        );
    };
    if request.files.is_empty() {
        return (
            "400 Bad Request".to_owned(),
            "application/json".to_owned(),
            "{\"error\":\"no files selected\"}".to_owned(),
        );
    }
    let output_dir = PathBuf::from(&request.output_dir);
    if std::fs::create_dir_all(&output_dir).is_err() {
        return (
            "400 Bad Request".to_owned(),
            "application/json".to_owned(),
            "{\"error\":\"cannot create the output folder\"}".to_owned(),
        );
    }

    let jobs: Vec<Job> = request
        .files
        .iter()
        .enumerate()
        .map(|(id, file)| Job::new(id, file, &output_dir))
        .collect();
    let count = jobs.len();
    if let Ok(mut queue) = server.queue.lock() {
        queue.clone_from(&jobs);
    }
    push_log(server, format!("queued {count} book(s)"));
    if server.sender.send(request).is_err() {
        return (
            "500 Internal Server Error".to_owned(),
            "application/json".to_owned(),
            "{\"error\":\"worker is gone\"}".to_owned(),
        );
    }
    (
        "200 OK".to_owned(),
        "application/json".to_owned(),
        serde_json::json!({ "queued": count }).to_string(),
    )
}

/// `GET /api/status`
fn status_response(server: &Server) -> (String, String, String) {
    let jobs = server
        .queue
        .lock()
        .map(|queue| queue.clone())
        .unwrap_or_default();
    let log = server.log.lock().map(|log| log.clone()).unwrap_or_default();
    let statuses: Vec<JobStatus> = jobs
        .iter()
        .map(|job| {
            let progress = progress_for(&job.output);
            let name = job
                .input
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
            JobStatus {
                id: job.id,
                name,
                input: job.input.display().to_string(),
                output: job.output.display().to_string(),
                state: job.state,
                message: job.message.clone(),
                done: progress.map_or(0, |value| value.done),
                total: progress.map_or(0, |value| value.total),
            }
        })
        .collect();
    let running = statuses
        .iter()
        .any(|job| matches!(job.state, JobState::Running));
    let status = Status {
        jobs: statuses,
        running,
        key_set: std::env::var("BOOKTRANS_API_KEY").is_ok()
            || std::env::var("OPENAI_API_KEY").is_ok(),
        log,
    };
    (
        "200 OK".to_owned(),
        "application/json".to_owned(),
        serde_json::to_string(&status).unwrap_or_else(|_| "{}".to_owned()),
    )
}

/// `POST /api/clear` — forgets finished jobs.
fn clear_response(server: &Server) -> (String, String, String) {
    if let Ok(mut queue) = server.queue.lock() {
        queue.retain(|job| !matches!(job.state, JobState::Done | JobState::Failed));
    }
    (
        "200 OK".to_owned(),
        "application/json".to_owned(),
        "{\"cleared\":true}".to_owned(),
    )
}

/// Decodes `%20` and friends in a query parameter.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Opens the page in the default browser, best effort.
fn open_browser(bind: &str) {
    let url = format!("http://{bind}");
    let _ = if cfg!(windows) {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", &url])
            .spawn()
    } else {
        std::process::Command::new("xdg-open").arg(&url).spawn()
    };
}

/// Home directory of the current user.
fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from)
}

/// Folder offered first in the file list.
fn default_dir() -> PathBuf {
    let downloads = home().join("Downloads").join("Telegram Desktop");
    if downloads.is_dir() {
        return downloads;
    }
    let plain = home().join("Downloads");
    if plain.is_dir() {
        return plain;
    }
    home()
}

/// The single-page application.
const PAGE: &str = r#"<!doctype html>
<html lang="ru">
<head>
<meta charset="utf-8">
<title>booktrans — перевод книг</title>
<style>
  :root { color-scheme: light dark; }
  body { font: 14px/1.45 system-ui, sans-serif; margin: 0; padding: 24px; max-width: 1180px; }
  h1 { font-size: 20px; margin: 0 0 4px; }
  .hint { opacity: .7; margin-bottom: 16px; }
  fieldset { border: 1px solid #8884; border-radius: 8px; padding: 12px; margin: 0 0 16px; }
  legend { padding: 0 6px; opacity: .8; }
  .row { display: flex; gap: 8px; align-items: center; margin-bottom: 8px; flex-wrap: wrap; }
  input[type=text], input[type=number], select { padding: 6px 8px; border: 1px solid #8886; border-radius: 6px; background: transparent; color: inherit; }
  input[type=text] { flex: 1 1 380px; }
  button { padding: 7px 14px; border-radius: 6px; border: 1px solid #8886; background: #2f6feb; color: #fff; cursor: pointer; }
  button.secondary { background: transparent; color: inherit; }
  button:disabled { opacity: .5; cursor: default; }
  table { width: 100%; border-collapse: collapse; }
  th, td { text-align: left; padding: 6px 8px; border-bottom: 1px solid #8883; vertical-align: top; }
  th { font-weight: 600; font-size: 12px; text-transform: uppercase; letter-spacing: .04em; opacity: .7; }
  .files { max-height: 320px; overflow: auto; border: 1px solid #8883; border-radius: 8px; }
  .files table td:first-child { width: 28px; }
  .size { opacity: .65; white-space: nowrap; }
  .bar { height: 6px; background: #8883; border-radius: 3px; overflow: hidden; margin-top: 4px; }
  .bar > div { height: 100%; background: #2f6feb; width: 0; transition: width .3s; }
  .state-pending { opacity: .65; }
  .state-running { color: #2f6feb; font-weight: 600; }
  .state-done { color: #1a7f37; font-weight: 600; }
  .state-failed { color: #cf222e; font-weight: 600; }
  pre { background: #8881; padding: 10px; border-radius: 8px; max-height: 180px; overflow: auto; font-size: 12px; }
  .grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(170px, 1fr)); gap: 8px; }
  label { display: block; font-size: 12px; opacity: .8; margin-bottom: 2px; }
</style>
</head>
<body>
<h1>booktrans</h1>
<div class="hint">Выбери книги, отметь нужные — перевод пойдёт по одной в порядке отметки.</div>

<fieldset>
  <legend>Книги</legend>
  <div class="row">
    <input id="dir" type="text" spellcheck="false">
    <button id="scan">Показать</button>
    <button id="all" class="secondary">Выбрать все</button>
    <button id="none" class="secondary">Снять все</button>
  </div>
  <div class="files"><table><tbody id="books"><tr><td colspan="4" class="hint">нажми «Показать»</td></tr></tbody></table></div>
</fieldset>

<fieldset>
  <legend>Параметры</legend>
  <div class="grid">
    <div><label>Модель</label><input id="model" type="text" value="truerouter/deepseek/deepseek-v4.1-flash-1017"></div>
    <div><label>base URL</label><input id="base_url" type="text" value="https://llm.trueconf.com/v1"></div>
    <div><label>reasoning effort</label>
      <select id="reasoning"><option value="none" selected>none</option><option value="low">low</option><option value="medium">medium</option><option value="">по умолчанию</option></select>
    </div>
    <div><label>символов в запросе</label><input id="chunk_chars" type="number" value="2000" min="200" max="20000"></div>
    <div><label>параллельных запросов</label><input id="concurrency" type="number" value="3" min="1" max="8"></div>
    <div><label>глоссарий (путь)</label><input id="glossary" type="text" placeholder="необязательно"></div>
    <div><label>папка результата</label><input id="output_dir" type="text"></div>
  </div>
  <div class="row" style="margin-top:10px">
    <label><input id="skip_frontmatter" type="checkbox"> без обложки и оглавления</label>
    <label><input id="translate_code" type="checkbox"> переводить код</label>
    <label><input id="dry_run" type="checkbox"> dry-run (эхо, без сети)</label>
  </div>
  <div class="row"><button id="start">Начать перевод</button><button id="clear" class="secondary">Очистить список</button><span id="notice" class="hint"></span></div>
</fieldset>

<fieldset>
  <legend>Очередь</legend>
  <table>
    <thead><tr><th>#</th><th>Книга</th><th>Состояние</th><th>Результат</th></tr></thead>
    <tbody id="jobs"><tr><td colspan="4" class="hint">пока пусто</td></tr></tbody>
  </table>
</fieldset>

<fieldset><legend>Лог</legend><pre id="log"></pre></fieldset>

<script>
const $ = (id) => document.getElementById(id);
const key = (job) => job.id + ':' + job.input;

function fmtSize(bytes) {
  const units = ['Б', 'КБ', 'МБ', 'ГБ'];
  let value = bytes, unit = 0;
  while (value >= 1024 && unit < units.length - 1) { value /= 1024; unit++; }
  return value.toFixed(value < 10 && unit > 0 ? 1 : 0) + ' ' + units[unit];
}

async function loadDefaults() {
  const response = await fetch('/api/files?dir=' + encodeURIComponent($('dir').value || ''));
  const data = await response.json();
  if (data.dir) $('dir').value = data.dir;
  if (data.error) { $('notice').textContent = data.error; return; }
  renderBooks(data.books);
}

function renderBooks(books) {
  const body = $('books');
  if (!books.length) { body.innerHTML = '<tr><td colspan="4" class="hint">в этой папке книг нет</td></tr>'; return; }
  body.innerHTML = '';
  for (const book of books) {
    const row = document.createElement('tr');
    row.innerHTML = `<td><input type="checkbox" data-path="${book.path.replace(/"/g, '&quot;')}"></td>
      <td>${book.name}<div class="size">${book.kind.toUpperCase()}</div></td>
      <td class="size">${fmtSize(book.size)}</td>
      <td class="size">${new Date(book.modified * 1000).toLocaleDateString()}</td>`;
    body.appendChild(row);
  }
}

function selected() {
  return [...document.querySelectorAll('#books input[type=checkbox]:checked')].map((box) => box.dataset.path);
}

async function start() {
  const files = selected();
  if (!files.length) { $('notice').textContent = 'отметь хотя бы одну книгу'; return; }
  $('notice').textContent = 'ставлю в очередь…';
  $('start').disabled = true;
  const payload = {
    files,
    output_dir: $('output_dir').value || '',
    model: $('model').value,
    base_url: $('base_url').value,
    concurrency: Number($('concurrency').value) || 3,
    chunk_chars: Number($('chunk_chars').value) || 2000,
    reasoning_effort: $('reasoning').value || null,
    glossary: $('glossary').value || null,
    translate_code: $('translate_code').checked,
    skip_frontmatter: $('skip_frontmatter').checked,
    dry_run: $('dry_run').checked
  };
  const response = await fetch('/api/start', {method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify(payload)});
  const data = await response.json();
  $('notice').textContent = data.error || ('в очереди: ' + data.queued);
  $('start').disabled = false;
  refresh();
}

function renderJobs(status) {
  const body = $('jobs');
  if (!status.jobs.length) { body.innerHTML = '<tr><td colspan="4" class="hint">пока пусто</td></tr>'; return; }
  body.innerHTML = '';
  for (const job of status.jobs) {
    const percent = job.total ? Math.round(job.done * 100 / job.total) : (job.state === 'done' ? 100 : 0);
    const details = job.state === 'running' && job.total
      ? `${job.done} / ${job.total} чанков`
      : (job.message || '');
    const row = document.createElement('tr');
    row.innerHTML = `<td class="size">${job.id + 1}</td>
      <td>${job.name}<div class="size">${job.output}</div></td>
      <td class="state-${job.state}">${job.state}<div class="bar"><div style="width:${percent}%"></div></div></td>
      <td class="size">${details}</td>`;
    body.appendChild(row);
  }
  $('log').textContent = status.log.join('\n');
  if (!status.jobs.some((job) => job.state === 'pending' || job.state === 'running')) {
    $('notice').textContent = 'всё готово';
  }
}

async function refresh() {
  const response = await fetch('/api/status');
  renderJobs(await response.json());
}

$('scan').onclick = loadDefaults;
$('dir').addEventListener('keydown', (event) => { if (event.key === 'Enter') loadDefaults(); });
$('all').onclick = () => document.querySelectorAll('#books input[type=checkbox]').forEach((box) => { box.checked = true; });
$('none').onclick = () => document.querySelectorAll('#books input[type=checkbox]').forEach((box) => { box.checked = false; });
$('start').onclick = start;
$('clear').onclick = async () => { await fetch('/api/clear', {method: 'POST'}); refresh(); };

(async () => {
  await loadDefaults();
  $('output_dir').value = $('output_dir').value || '';
  refresh();
  setInterval(refresh, 1500);
})();
</script>
</body>
</html>
"#;
