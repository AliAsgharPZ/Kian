use crate::error::{ErrorCode, KianError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

impl Method {
    pub fn as_str(&self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Delete => "DELETE",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Request {
    pub method: Method,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub params: Vec<(String, String)>,
}

impl Request {
    pub fn new(method: Method, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            headers: Vec::new(),
            body: None,
            params: Vec::new(),
        }
    }

    pub fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Response {
    pub fn new(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.into(),
        }
    }

    /// JSON body supplied pre-serialized (no serde in slice 1: zero dependencies).
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            headers: vec![("content-type".to_string(), "application/json".to_string())],
            body: body.into(),
        }
    }
}

pub type Handler = Box<dyn Fn(&Request) -> Result<Response> + Send + Sync>;

struct Route {
    method: Method,
    segments: Vec<String>,
    handler: Handler,
}

fn segments_of(path: &str) -> Vec<String> {
    // Normalization (identical in both editions): query string stripped,
    // repeated/trailing slashes collapsed, paths case-sensitive.
    let clean = path.split('?').next().unwrap_or(path);
    clean
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

fn shape_of(segments: &[String]) -> Vec<&str> {
    // Parameter names do not distinguish routes: /users/:id == /users/:userId.
    segments
        .iter()
        .map(|s| if s.starts_with(':') { ":" } else { s.as_str() })
        .collect()
}

fn decode_param(value: &str) -> String {
    // Minimal percent-decoding; malformed sequences stay literal.
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// In-memory router: method + path pattern (`/users/:id`), no sockets.
#[derive(Default)]
pub struct Router {
    routes: Vec<Route>,
}

impl Router {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(
        &mut self,
        method: Method,
        pattern: &str,
        handler: impl Fn(&Request) -> Result<Response> + Send + Sync + 'static,
    ) -> Result<&mut Self> {
        if !pattern.starts_with('/') {
            return Err(KianError::new(
                ErrorCode::RouteNotFound,
                format!("Route pattern must start with \"/\": {pattern}"),
            )
            .with_detail("pattern", pattern));
        }
        let pattern_segments = segments_of(pattern);
        let shape = shape_of(&pattern_segments);
        if self
            .routes
            .iter()
            .any(|r| r.method == method && shape_of(&r.segments) == shape)
        {
            return Err(KianError::new(
                ErrorCode::RouteDuplicate,
                format!("Duplicate route: {} {pattern}", method.as_str()),
            )
            .with_remediation("Register each method + path pattern once.")
            .with_detail("method", method.as_str())
            .with_detail("pattern", pattern));
        }
        self.routes.push(Route {
            method,
            segments: segments_of(pattern),
            handler: Box::new(handler),
        });
        Ok(self)
    }

    pub fn get(
        &mut self,
        pattern: &str,
        handler: impl Fn(&Request) -> Result<Response> + Send + Sync + 'static,
    ) -> Result<&mut Self> {
        self.add(Method::Get, pattern, handler)
    }

    pub fn post(
        &mut self,
        pattern: &str,
        handler: impl Fn(&Request) -> Result<Response> + Send + Sync + 'static,
    ) -> Result<&mut Self> {
        self.add(Method::Post, pattern, handler)
    }

    pub fn dispatch(&self, request: Request) -> Result<Response> {
        let path_segments = segments_of(&request.path);
        let mut allowed: Vec<&'static str> = Vec::new();
        type BestMatch<'a> = (&'a Route, Vec<(String, String)>, usize);
        let mut best: Option<BestMatch<'_>> = None;

        for route in &self.routes {
            if route.segments.len() != path_segments.len() {
                continue;
            }
            let mut params: Vec<(String, String)> = Vec::new();
            let mut matched = true;
            for (seg, actual) in route.segments.iter().zip(path_segments.iter()) {
                if let Some(name) = seg.strip_prefix(':') {
                    params.push((name.to_string(), decode_param(actual)));
                } else if seg != actual {
                    matched = false;
                    break;
                }
            }
            if !matched {
                continue;
            }
            if route.method != request.method {
                if !allowed.contains(&route.method.as_str()) {
                    allowed.push(route.method.as_str());
                }
                continue;
            }
            // Static segments beat parameters; ties keep registration order.
            let params_count = params.len();
            if best
                .as_ref()
                .is_none_or(|(_, _, count)| params_count < *count)
            {
                best = Some((route, params, params_count));
            }
        }
        allowed.sort_unstable();

        if let Some((route, params, _)) = best {
            let mut req = request.clone();
            req.params = params;
            return (route.handler)(&req);
        }

        if !allowed.is_empty() {
            return Err(KianError::new(
                ErrorCode::RouteMethodNotAllowed,
                format!(
                    "Method {} not allowed for {}. Allowed: {}",
                    request.method.as_str(),
                    request.path,
                    allowed.join(", ")
                ),
            )
            .with_detail("method", request.method.as_str())
            .with_detail("path", request.path.clone())
            .with_detail("allowedMethods", allowed.join(",")));
        }
        Err(KianError::new(
            ErrorCode::RouteNotFound,
            format!("No route for {} {}.", request.method.as_str(), request.path),
        )
        .with_detail("method", request.method.as_str())
        .with_detail("path", request.path.clone()))
    }
}
