use kian_core::{App, AppConfig, Method, Request, Response};

fn main() -> kian_core::Result<()> {
    let mut app = App::new(AppConfig::new("demo"))?;
    app.router_mut().get("/users/:id", |req| {
        Ok(Response::json(
            200,
            format!("{{\"id\":\"{}\"}}", req.param("id").unwrap_or("")),
        ))
    })?;
    app.start()?;
    let res = app.dispatch(Request::new(Method::Get, "/users/42"))?;
    println!("{} {}", res.status, res.body);
    app.stop()?;
    Ok(())
}
