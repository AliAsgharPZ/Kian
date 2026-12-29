//! Practical example: a tiny in-memory task API.
//!
//! Shows, in one runnable file: validated config + profile, capability
//! check, onion middleware, routing with params, JSON body extraction
//! against a schema (defaults applied, no coercion), RFC 9457 problem
//! responses for failures, and a background job with retry.
//!
//! Run from editions/rust:
//!   cargo run --example task_api

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kian_core::{
    extract_json_body_with, problem_response, App, AppConfig, ErrorCode, JobOptions, JobQueue,
    KianError, Method, Profile, Request, Response, Schema, Value,
};

#[derive(Clone)]
struct Task {
    id: u64,
    title: String,
    priority: String,
    done: bool,
}

impl Task {
    fn to_json(&self) -> String {
        // Titles in this example are plain ASCII; a real app would use a
        // JSON serializer. Kian core is zero-dependency, so Response::json
        // takes a pre-serialized body.
        format!(
            "{{\"id\":{},\"title\":\"{}\",\"priority\":\"{}\",\"done\":{}}}",
            self.id, self.title, self.priority, self.done
        )
    }
}

fn create_task_schema() -> Schema {
    Schema::object(vec![
        (
            "title",
            Schema::string()
                .min_length(1)
                .unwrap()
                .max_length(80)
                .unwrap(),
        ),
        (
            "priority",
            Schema::enumeration(&["low", "normal", "high"])
                .unwrap()
                .default(Value::from("normal"))
                .unwrap(),
        ),
        (
            "done",
            Schema::boolean().default(Value::Bool(false)).unwrap(),
        ),
    ])
    .unwrap()
}

fn field<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    match value {
        Value::Object(entries) => entries
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .map(|(_, v)| v),
        _ => None,
    }
}

fn as_str(value: Option<&Value>) -> &str {
    match value {
        Some(Value::String(text)) => text,
        _ => "",
    }
}

fn main() -> kian_core::Result<()> {
    let store: Arc<Mutex<BTreeMap<u64, Task>>> = Arc::new(Mutex::new(BTreeMap::new()));
    let next_id = Arc::new(Mutex::new(1u64));

    let mut app = App::new(AppConfig::new("task-api").with_profile(Profile::Test))?;
    app.require_capability("jobs.queue")?;

    // Middleware runs around matched routes only; first registered is outermost.
    app.router_mut().use_middleware(|req, next| {
        req.context_set("requestId", req.request_id.clone());
        let mut res = next()?;
        res.headers.push(("x-task-api".into(), "1".into()));
        Ok(res)
    });

    let schema = create_task_schema();
    let store_in_create = Arc::clone(&store);
    let next_in_create = Arc::clone(&next_id);
    app.router_mut().post("/tasks", move |req| {
        let input = extract_json_body_with(req, &schema)?;
        let mut id = next_in_create.lock().unwrap();
        let task = Task {
            id: *id,
            title: as_str(field(&input, "title")).to_string(),
            priority: as_str(field(&input, "priority")).to_string(),
            done: matches!(field(&input, "done"), Some(Value::Bool(true))),
        };
        *id += 1;
        let body = task.to_json();
        store_in_create.lock().unwrap().insert(task.id, task);
        Ok(Response::json(201, body))
    })?;

    let store_in_get = Arc::clone(&store);
    app.router_mut().get("/tasks/:id", move |req| {
        let id: u64 = req.param("id").unwrap_or("").parse().unwrap_or(0);
        match store_in_get.lock().unwrap().get(&id) {
            Some(task) => Ok(Response::json(200, task.to_json())),
            None => Err(KianError::new(
                ErrorCode::RouteNotFound,
                format!("No task {id}."),
            )),
        }
    })?;

    app.start()?;

    // Dispatch in-process; swap this for HttpServer::bind to answer real
    // HTTP requests with the same handlers.
    let call = |method: Method, path: &str, body: Option<&str>| -> Response {
        let mut request = Request::new(method, path).with_request_id("example-1");
        request.body = body.map(str::to_string);
        match app.dispatch(request) {
            Ok(res) => res,
            Err(err) => problem_response(&err, Some("example-1")),
        }
    };

    let created = call(
        Method::Post,
        "/tasks",
        Some("{\"title\":\"Write the quickstart\",\"priority\":\"high\"}"),
    );
    println!("{} {}", created.status, created.body);

    let fetched = call(Method::Get, "/tasks/1", None);
    println!("{} {}", fetched.status, fetched.body);

    // Invalid input: empty title and an unknown field. Validation collects
    // every error; the wire answer is a problem response, details stay local.
    let invalid = call(
        Method::Post,
        "/tasks",
        Some("{\"title\":\"\",\"surprise\":true}"),
    );
    println!("{} {}", invalid.status, invalid.body);

    let missing = call(Method::Get, "/tasks/99", None);
    println!("{} {}", missing.status, missing.body);

    app.stop()?;

    // Background job with retry: first attempt fails, second succeeds.
    let queue = JobQueue::with_concurrency(1)?;
    queue.register("notify", |payload, ctx| {
        if ctx.attempt() == 1 {
            return Err(KianError::new(ErrorCode::HandlerError, "mailbox busy"));
        }
        let task_id = match field(&payload, "taskId") {
            Some(Value::Number(n)) => *n as u64,
            _ => 0,
        };
        println!(
            "notified {{\"taskId\":{task_id}}} attempt {}",
            ctx.attempt()
        );
        Ok(Value::Null)
    })?;

    let job_id = queue.enqueue(
        "notify",
        Value::Object(vec![("taskId".into(), Value::Number(1.0))]),
        JobOptions::default()
            .with_max_attempts(2)
            .with_retry_delay(Duration::from_millis(1)),
    )?;
    let job = queue.wait(&job_id)?;
    println!(
        "job {} {} attempts {}",
        job.id,
        job.state.as_str(),
        job.attempts
    );
    queue.close();

    Ok(())
}
