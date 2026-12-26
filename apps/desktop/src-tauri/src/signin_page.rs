//! The page a coding agent's sign-in request opens in the user's browser. The user may be away
//! when an agent asks, and a login only waits so long, so this page does the waiting: it keeps
//! nothing awake, never expires, and starts the login when they click. Its own tab then goes on to
//! the login's page. The panel's Sign in needs none of this: there the user is at hand.

use crate::app::App;
use crate::boat::plain;
use crate::machine::login::{Cancelled, LoginStep, OpenPage};
use crate::machine::signin::Agent;
use crate::mcp::{local_host, MCP_PORT};
use anyhow::Result;
use axum::extract::{Path, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ORIGIN};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::oneshot;

const PAGE: &str = include_str!("signin_page.html");
const BRAND: &str = include_str!("../../src/brand.css");
const ICON: &[u8] = include_bytes!("../icons/128x128@2x.png");
/// Its own inline script and style, and nothing from or inside another site.
const POLICY: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// What the user signs in to on a machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignIn {
    Agent(Agent),
    /// Their T3 account, to turn T3 Connect on.
    Connect,
}

impl SignIn {
    /// As in the page's address.
    fn slug(self) -> &'static str {
        self.instance_id().unwrap_or("connect")
    }

    fn from_slug(slug: &str) -> Option<Self> {
        if slug == Self::Connect.slug() { Some(Self::Connect) } else { Agent::from_instance(slug).map(Self::Agent) }
    }

    /// As its login on the machine is known by.
    fn instance_id(self) -> Option<&'static str> {
        match self {
            Self::Agent(agent) => Some(agent.instance_id()),
            Self::Connect => None,
        }
    }
}

/// The page's address. It holds all the page needs, so an open tab works on after t3boat restarts.
pub fn url(machine_id: &str, what: SignIn) -> String {
    format!("http://127.0.0.1:{MCP_PORT}/sign-in/{machine_id}/{}", what.slug())
}

/// What the page shows.
#[derive(Clone, Debug, Serialize)]
pub struct About {
    machine: String,
    /// The agent's name; none for T3 Connect.
    agent: Option<String>,
    done: bool,
    /// How far a login running there for it is.
    step: Option<LoginStep>,
}

/// Where a started login leads.
#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Next {
    /// Its page.
    Url(String),
    /// It needed none: still signed in from before.
    Done(bool),
}

/// What the page asks of the app; a trait so its guards are testable without a real one.
pub trait SignIns: Send + Sync + 'static {
    /// None once the machine is gone.
    fn about(&self, machine: &str, what: SignIn) -> Option<About>;
    /// Resolves once the login's page is there, or it ended before that.
    fn start(self: Arc<Self>, machine: String, what: SignIn) -> impl Future<Output = Result<Next>> + Send;
}

impl SignIns for App {
    fn about(&self, machine: &str, what: SignIn) -> Option<About> {
        let m = self.machine(machine).ok()?;
        let (agent, done) = match what {
            SignIn::Agent(agent) => {
                let known = m.agent(agent);
                let done = known.as_ref().is_some_and(|a| a.status == "authenticated");
                (Some(known.map_or_else(|| agent.name().to_owned(), |a| a.name)), done)
            }
            SignIn::Connect => (None, m.record().connect),
        };
        let step = m.login_view().filter(|l| l.instance_id.as_deref() == what.instance_id()).map(|l| l.step);
        Some(About { machine: m.record().name, agent, done, step })
    }

    async fn start(self: Arc<Self>, machine: String, what: SignIn) -> Result<Next> {
        let m = self.machine(&machine)?;
        // The user came back from it: the same page again.
        if let Some(page) = m.login_page(what.instance_id()) {
            return Ok(Next::Url(page));
        }
        let (to_page, page) = oneshot::channel();
        // The tab closed meanwhile: nobody goes on to the page.
        let open: OpenPage = Box::new(move |url| to_page.send(url.to_owned()).map_err(|_| Cancelled.into()));
        let (to_end, ended) = oneshot::channel();
        tokio::spawn(async move {
            let result = match what {
                SignIn::Agent(agent) => self.sign_in(&m, agent, open).await,
                SignIn::Connect => m.turn_on_connect(open).await,
            };
            // The tab went on to the login's page, so it can't say this. A cancel needs no telling.
            if let Err(Err(e)) = to_end.send(result)
                && !e.is::<Cancelled>()
            {
                tracing::warn!("the {} sign-in on {}: {e:#}", what.slug(), m.id());
                self.shared.notify(format!("{}: that didn't work", m.record().name), plain(&e));
            }
        });
        tokio::select! {
            biased;
            Ok(url) = page => Ok(Next::Url(url)),
            ended = ended => ended?.map(|()| Next::Done(true)),
        }
    }
}

pub fn router<T: SignIns>(app: Arc<T>) -> Router {
    Router::new()
        .route("/sign-in/icon.png", get(|| async { ([(CONTENT_TYPE, "image/png")], ICON) }))
        .route("/sign-in/{machine}/{what}", get(page))
        .route("/sign-in/{machine}/{what}/state", get(about::<T>))
        .route("/sign-in/{machine}/{what}/start", post(start::<T>))
        .with_state(app)
}

async fn page(headers: HeaderMap) -> Response {
    if local_host(&headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    // The panel's colors; its fonts are bundled with the panel, so the system's stand in.
    let brand: String = BRAND.lines().filter(|l| !l.starts_with("@import")).collect::<Vec<_>>().join("\n");
    let headers = [(CONTENT_SECURITY_POLICY, POLICY), (CACHE_CONTROL, "no-store")];
    (headers, Html(PAGE.replace("/* brand.css */", &brand))).into_response()
}

async fn about<T: SignIns>(State(app): State<Arc<T>>, headers: HeaderMap, Path((machine, what)): Path<(String, String)>) -> Response {
    if local_host(&headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    match SignIn::from_slug(&what).and_then(|what| app.about(&machine, what)) {
        Some(about) => Json(about).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn start<T: SignIns>(State(app): State<Arc<T>>, headers: HeaderMap, Path((machine, what)): Path<(String, String)>) -> Response {
    // Only this page: another site's, or another server's here, sends its own `Origin`.
    let own = local_host(&headers).is_some_and(|host| {
        headers.get(ORIGIN).and_then(|o| o.to_str().ok()).is_some_and(|o| o == format!("http://{host}"))
    });
    if !own {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(what) = SignIn::from_slug(&what) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match app.start(machine, what).await {
        Ok(next) => Json(next).into_response(),
        Err(e) => (StatusCode::CONFLICT, Json(json!({ "error": plain(&e) }))).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;

    /// Has one machine, "dev"; its Codex can't be signed in.
    struct Fake;

    impl SignIns for Fake {
        fn about(&self, machine: &str, what: SignIn) -> Option<About> {
            (machine == "dev").then(|| About {
                machine: "dev".into(),
                agent: what.instance_id().map(str::to_owned),
                done: false,
                step: None,
            })
        }

        async fn start(self: Arc<Self>, _: String, what: SignIn) -> Result<Next> {
            match what {
                SignIn::Agent(Agent::Claude) => Ok(Next::Url("https://claude.com/x".into())),
                SignIn::Agent(Agent::Codex) => bail!("no disk"),
                SignIn::Connect => Ok(Next::Done(true)),
            }
        }
    }

    async fn serve() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(Arc::new(Fake))).await });
        format!("http://{addr}")
    }

    async fn ask(req: reqwest::RequestBuilder) -> (u16, String) {
        let res = req.send().await.unwrap();
        (res.status().as_u16(), res.text().await.unwrap())
    }

    #[test]
    fn addresses_name_what_to_sign_in_to() {
        for what in [SignIn::Agent(Agent::Claude), SignIn::Agent(Agent::Codex), SignIn::Connect] {
            assert_eq!(SignIn::from_slug(what.slug()), Some(what));
            assert!(url("bx_1", what).ends_with(&format!("/sign-in/bx_1/{}", what.slug())));
        }
        assert_eq!(SignIn::from_slug("claude_work"), None);
    }

    #[tokio::test]
    async fn the_page_starts_a_sign_in_and_says_how_it_went() {
        let (at, web) = (serve().await, reqwest::Client::new());
        let (status, html) = ask(web.get(format!("{at}/sign-in/dev/codex"))).await;
        assert_eq!(status, 200);
        assert!(html.contains("--accent: var(--ocean)") && !html.contains("@import"));
        let state = |path: &str| ask(web.get(format!("{at}/sign-in/{path}/state")));
        assert_eq!(state("dev/connect").await, (200, r#"{"machine":"dev","agent":null,"done":false,"step":null}"#.into()));
        assert_eq!(state("gone/codex").await.0, 404);
        assert_eq!(state("dev/claude_work").await.0, 404);
        let start = |what: &str| ask(web.post(format!("{at}/sign-in/dev/{what}/start")).header("origin", &at));
        assert_eq!(start("claudeAgent").await, (200, r#"{"url":"https://claude.com/x"}"#.into()));
        assert_eq!(start("connect").await, (200, r#"{"done":true}"#.into()));
        assert_eq!(start("codex").await, (409, r#"{"error":"no disk"}"#.into()));
    }

    #[tokio::test]
    async fn no_other_page_can_start_or_read_one() {
        let (at, web) = (serve().await, reqwest::Client::new());
        let start = || web.post(format!("{at}/sign-in/dev/claudeAgent/start"));
        assert_eq!(ask(start()).await.0, 403);
        for origin in ["https://evil.example", "http://localhost:3000", "null"] {
            assert_eq!(ask(start().header("origin", origin)).await.0, 403, "{origin}");
        }
        // A name that leads here: its page is its own origin.
        let rebound = start().header("host", "evil.example").header("origin", "http://evil.example");
        assert_eq!(ask(rebound).await.0, 403);
        for path in ["", "/state"] {
            let get = web.get(format!("{at}/sign-in/dev/claudeAgent{path}")).header("host", "evil.example");
            assert_eq!(ask(get).await.0, 403);
        }
        let page = web.get(format!("{at}/sign-in/dev/claudeAgent")).send().await.unwrap();
        assert!(page.headers()["content-security-policy"].to_str().unwrap().contains("frame-ancestors 'none'"));
    }
}
