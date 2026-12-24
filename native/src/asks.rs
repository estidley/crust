//! What scripts load by themselves: `fetch`, modules and `WebSocket`s. Other
//! sites have to agree before a script can read their answers.

use crate::cache::{Mode, Reader};
use crate::net::{Begun, Failure, Net, Reply, describe, is_web, origin_of, same_site};
use blitz_traits::net::{Body, Method, Request, Url};
use futures_util::{SinkExt, StreamExt};
use reqwest::StatusCode;
use reqwest::cookie::CookieStore;
use reqwest::header::{self, HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::{client::generate_key, derive_accept_key};
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Message, Role};

type Line = WebSocketStream<reqwest::Upgraded>;

/// Requests with these can't do more than a link or a form could.
const SIMPLE: [Method; 3] = [Method::GET, Method::HEAD, Method::POST];

/// Headers a site always lets scripts of other sites read.
const OPEN_HEADERS: [&str; 6] = [
    "cache-control",
    "content-language",
    "content-type",
    "expires",
    "last-modified",
    "pragma",
];

/// Headers that say something about the browser, which scripts can't fake.
const OWN_HEADERS: [&str; 16] = [
    "accept-charset",
    "accept-encoding",
    "connection",
    "content-length",
    "cookie",
    "cookie2",
    "date",
    "expect",
    "host",
    "keep-alive",
    "origin",
    "referer",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// What a script asks `fetch` for.
#[derive(Deserialize)]
pub struct Asked {
    pub url: Url,
    pub method: String,
    pub headers: Vec<(String, String)>,
    /// One character per byte.
    pub body: Option<String>,
    pub cookies: bool,
    #[serde(default)]
    pub cache: Mode,
}

/// What a script sends through a `WebSocket`.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sent {
    Text(String),
    /// One character per byte.
    Bytes(String),
    Close(u16, String),
}

impl Net {
    /// Loads a script that another script on `page` added.
    pub async fn script(&self, url: Url, page: &Url) -> Result<String, Failure> {
        let mut request = Request::get(url);
        self.check(&mut request.url, page, "script")?;
        let same = same_site(page, &request.url);
        let reader = Reader::new(page, same);
        let url = request.url.clone();
        let reply = self.ask(same, request, None, Some(&reader)).await?;
        let code = reply.sound()?.text();
        self.ahead.needed(self, page, &url, same, code.len());
        Ok(code)
    }

    /// Loads a module for a script on `page`.
    pub async fn module(&self, url: Url, page: &Url) -> Result<Reply, Failure> {
        let asked = Asked {
            url,
            method: "GET".to_owned(),
            headers: Vec::new(),
            body: None,
            cookies: true,
            cache: Mode::Default,
        };
        self.fetch(asked, page).await?.whole().await?.sound()
    }

    /// Loads something a script on `page` wants to read.
    pub async fn fetch(&self, asked: Asked, page: &Url) -> Result<Begun, Failure> {
        let mut request = Request::get(asked.url);
        self.check(&mut request.url, page, "xmlhttprequest")?;
        request.method = Method::from_bytes(asked.method.as_bytes()).map_err(Failure::other)?;
        let forbidden = [Method::CONNECT, Method::TRACE].contains(&request.method);
        if forbidden || request.url.scheme() == "file" {
            return Err(Failure::NotAllowed);
        }
        for (name, value) in asked.headers {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(Failure::other)?;
            let value = HeaderValue::from_str(&value).map_err(Failure::other)?;
            if !is_crusts_own(&name) {
                request.headers.append(name, value);
            }
        }
        if let Some(body) = asked.body {
            request.body = Body::Bytes(bytes(&body).into());
        }
        let same = page.origin() == request.url.origin();
        let origin = origin_of(page);
        if !same && is_web(&request.url) {
            self.ask_first(&request, &origin).await?;
        }
        let reads = [Method::GET, Method::HEAD].contains(&request.method);
        let shown = (!same || !reads).then(|| origin.clone());
        let own = same && asked.cookies;
        let mut reader = Reader::new(page, own);
        reader.mode = asked.cache;
        // Caches on the way have to know, too.
        let rule = match asked.cache {
            Mode::NoStore | Mode::Reload => Some("no-cache"),
            Mode::NoCache => Some("max-age=0"),
            Mode::Default | Mode::ForceCache | Mode::OnlyIfCached => None,
        };
        if let Some(rule) = rule {
            let place = request.headers.entry(header::CACHE_CONTROL);
            place.or_insert(HeaderValue::from_static(rule));
        }
        let reply = self
            .start_asking(own, request, shown, Some(&reader))
            .await?;
        let allowed = reply.url().scheme() == "data"
            || reply.url().origin() == page.origin()
            || lets_in(reply.headers(), &origin);
        allowed.then_some(reply).ok_or(Failure::NotAllowed)
    }

    /// Asks another site whether a request that could change something is fine.
    async fn ask_first(&self, request: &Request, origin: &str) -> Result<(), Failure> {
        let (method, special) = (&request.method, special_headers(&request.headers));
        let simple = SIMPLE.contains(method);
        if simple && special.is_empty() {
            return Ok(());
        }
        let mut question = Request::get(request.url.clone());
        question.method = Method::OPTIONS;
        let mut add = |name, value: &str| {
            let value = HeaderValue::from_str(value).map_err(Failure::other)?;
            question.headers.insert(name, value);
            Ok::<_, Failure>(())
        };
        add(header::ACCESS_CONTROL_REQUEST_METHOD, method.as_str())?;
        if !special.is_empty() {
            add(header::ACCESS_CONTROL_REQUEST_HEADERS, &special.join(","))?;
        }
        let answer = self
            .ask(false, question, Some(origin.to_owned()), None)
            .await?;
        let methods = words(answer.headers.get(header::ACCESS_CONTROL_ALLOW_METHODS));
        let names = words(answer.headers.get(header::ACCESS_CONTROL_ALLOW_HEADERS));
        let says = |list: &[String], wanted: &str| {
            list.iter()
                .any(|word| word == "*" || word.eq_ignore_ascii_case(wanted))
        };
        let agreed = answer.status.is_success()
            && answer.url == request.url
            && lets_in(&answer.headers, origin)
            && (simple || says(&methods, method.as_str()))
            && special.iter().all(|name| says(&names, name));
        agreed.then_some(()).ok_or(Failure::NotAllowed)
    }

    /// Runs a `WebSocket` for a script on `page` until either side closes it.
    pub async fn socket(
        &self,
        url: Url,
        protocols: Vec<String>,
        page: &Url,
        orders: UnboundedReceiver<Sent>,
        tell: impl Fn(Value) + Sync,
    ) {
        let end = match self.connect(&url, &protocols, page).await {
            Ok((line, protocol)) => {
                tell(json!({ "socket": "open", "protocol": protocol }));
                talk(line, orders, &tell).await
            }
            Err(error) => {
                tell(json!({ "socket": "error", "error": error.to_string() }));
                None
            }
        };
        let clean = end.is_some();
        let (code, reason) = end.unwrap_or((1006, String::new()));
        tell(json!({ "socket": "close", "code": code, "reason": reason, "clean": clean }));
    }

    async fn connect(
        &self,
        url: &Url,
        protocols: &[String],
        page: &Url,
    ) -> Result<(Line, String), Failure> {
        // A WebSocket starts as an ordinary request.
        let rest = url.as_str().strip_prefix("ws");
        let url = rest.map(|rest| Url::parse(&format!("http{rest}")));
        let mut url = url.ok_or(Failure::NotAllowed)?.map_err(Failure::other)?;
        self.check(&mut url, page, "websocket")?;
        let key = generate_key();
        let mut call = self
            .line
            .get(url.clone())
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket")
            .header(header::SEC_WEBSOCKET_VERSION, "13")
            .header(header::SEC_WEBSOCKET_KEY, &key)
            .header(header::ORIGIN, origin_of(page));
        if !protocols.is_empty() {
            call = call.header(header::SEC_WEBSOCKET_PROTOCOL, protocols.join(", "));
        }
        if same_site(page, &url)
            && let Some(cookies) = self.cookies.cookies(&url)
        {
            call = call.header(header::COOKIE, cookies);
        }
        let reply = call.send().await.map_err(|error| describe(&error))?;
        let says = |name: HeaderName| {
            let value = reply.headers().get(name);
            value.and_then(|value| value.to_str().ok())
        };
        let accept = derive_accept_key(key.as_bytes());
        let right_key = says(header::SEC_WEBSOCKET_ACCEPT) == Some(accept.as_str());
        let protocol = says(header::SEC_WEBSOCKET_PROTOCOL).unwrap_or_default();
        let protocol = protocol.to_owned();
        let known = protocol.is_empty() || protocols.contains(&protocol);
        if reply.status() != StatusCode::SWITCHING_PROTOCOLS || !right_key || !known {
            return Err(Failure::Status(reply.status().as_u16()));
        }
        let line = reply.upgrade().await.map_err(|error| describe(&error))?;
        let line = WebSocketStream::from_raw_socket(line, Role::Client, None).await;
        Ok((line, protocol))
    }
}

/// Passes messages both ways. Says how the other side ended it, if it did.
async fn talk(
    mut line: Line,
    mut orders: UnboundedReceiver<Sent>,
    tell: &(impl Fn(Value) + Sync),
) -> Option<(u16, String)> {
    loop {
        tokio::select! {
            order = orders.recv() => {
                let message = match order {
                    Some(Sent::Text(text)) => Message::text(text),
                    Some(Sent::Bytes(text)) => Message::binary(bytes(&text)),
                    Some(Sent::Close(code, reason)) => Message::Close(Some(CloseFrame {
                        code: code.into(),
                        reason: reason.into(),
                    })),
                    // The page is gone.
                    None => {
                        let _ = line.close(None).await;
                        return None;
                    }
                };
                line.send(message).await.ok()?;
            }
            news = line.next() => match news?.ok()? {
                Message::Text(text) => {
                    tell(json!({ "socket": "message", "text": text.as_str() }));
                }
                Message::Binary(data) => {
                    tell(json!({ "socket": "message", "bytes": latin1(&data) }));
                }
                Message::Close(frame) => {
                    let _ = line.flush().await;
                    return Some(frame.map_or((1005, String::new()), |frame| {
                        (frame.code.into(), frame.reason.as_str().to_owned())
                    }));
                }
                _ => {}
            },
        }
    }
}

/// The answer as `fetch` in `web/` wants it.
pub fn for_scripts(reply: &Reply, page: &Url) -> Value {
    let mut answer = head_for_scripts(reply.status, &reply.url, &reply.headers, page);
    add_body(&mut answer, &reply.body);
    answer
}

pub fn add_body(answer: &mut Value, body: &[u8]) {
    match std::str::from_utf8(body) {
        Ok(text) => answer["text"] = text.into(),
        Err(_) => answer["bytes"] = latin1(body).into(),
    }
}

/// What scripts may know about an answer before they read what it says.
pub fn head_for_scripts(status: StatusCode, url: &Url, headers: &HeaderMap, page: &Url) -> Value {
    let own = page.origin() == url.origin();
    let named = words(headers.get(header::ACCESS_CONTROL_EXPOSE_HEADERS));
    let shown = |name: &str| {
        let open = own || OPEN_HEADERS.contains(&name);
        name != "set-cookie" && (open || named.iter().any(|word| word == "*" || word == name))
    };
    let headers = headers.iter();
    let headers = headers.filter(|(name, _)| shown(name.as_str()));
    let headers = headers.map(|(name, value)| (name.as_str(), latin1(value.as_bytes())));
    json!({
        "status": status.as_u16(),
        "reason": status.canonical_reason().unwrap_or_default(),
        "url": url.as_str(),
        "headers": headers.collect::<Vec<_>>(),
    })
}

/// Whether a site lets scripts from `origin` read its answer.
pub fn lets_in(headers: &HeaderMap, origin: &str) -> bool {
    let answer = headers.get(header::ACCESS_CONTROL_ALLOW_ORIGIN);
    answer.is_some_and(|value| value == "*" || value.as_bytes() == origin.as_bytes())
}

/// A list in a header, in lower case.
fn words(list: Option<&HeaderValue>) -> Vec<String> {
    let list = list.and_then(|list| list.to_str().ok()).unwrap_or_default();
    let words = list.split(',').map(|word| word.trim().to_ascii_lowercase());
    words.filter(|word| !word.is_empty()).collect()
}

fn is_crusts_own(name: &HeaderName) -> bool {
    let name = name.as_str();
    let starts = ["sec-", "proxy-", "access-control-request-"];
    OWN_HEADERS.contains(&name) || starts.iter().any(|start| name.starts_with(start))
}

/// The headers another site has to agree to first, sorted.
fn special_headers(headers: &HeaderMap) -> Vec<String> {
    let usual = |name: &HeaderName, value: &HeaderValue| match name.as_str() {
        "accept" | "accept-language" | "content-language" => value.len() <= 128,
        "content-type" => {
            let kind = value.to_str().unwrap_or_default().to_ascii_lowercase();
            let kind = kind.split(';').next().unwrap_or_default().trim();
            let form = ["application/x-www-form-urlencoded", "multipart/form-data"];
            form.contains(&kind) || kind == "text/plain"
        }
        _ => false,
    };
    let special = headers.iter().filter(|(name, value)| !usual(name, value));
    let mut names: Vec<_> = special.map(|(name, _)| name.to_string()).collect();
    names.sort();
    names.dedup();
    names
}

/// Bytes as text with one character per byte, which is how scripts get them.
pub fn latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

pub fn bytes(latin1: &str) -> Vec<u8> {
    latin1.chars().map(|letter| letter as u8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_before_sending_unusual_requests() {
        let special = |list: &[(&'static str, &'static str)]| {
            let pairs = list.iter().map(|(name, value)| {
                let value = HeaderValue::from_static(value);
                (HeaderName::from_static(name), value)
            });
            special_headers(&pairs.collect())
        };
        let form = ("content-type", "text/plain; charset=utf-8");
        assert!(special(&[("accept", "*/*"), form]).is_empty());
        let json = ("content-type", "application/json");
        assert_eq!(
            special(&[("x-token", "1"), json]),
            ["content-type", "x-token"]
        );
    }

    #[test]
    fn scripts_cannot_fake_who_they_are() {
        for name in [
            "cookie",
            "host",
            "origin",
            "sec-fetch-site",
            "proxy-authorization",
        ] {
            assert!(is_crusts_own(&HeaderName::from_static(name)), "{name}");
        }
        assert!(!is_crusts_own(&HeaderName::from_static("authorization")));
    }

    #[test]
    fn other_sites_decide_who_reads_their_answers() {
        let answer = |value| {
            let mut headers = HeaderMap::new();
            let value = HeaderValue::from_static(value);
            headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, value);
            lets_in(&headers, "https://a.test")
        };
        assert!(answer("*") && answer("https://a.test") && !answer("https://b.test"));
        assert!(!lets_in(&HeaderMap::new(), "https://a.test"));
    }

    #[test]
    fn bytes_survive_the_trip_through_scripts() {
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(bytes(&latin1(&all)), all);
    }
}
