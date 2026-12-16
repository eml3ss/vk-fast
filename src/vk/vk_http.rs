//! The HTTP client for VK's API and QR sign-in.
//!
//! A blocking `reqwest` client (rustls, Mozilla's root certificates) with
//! redirects under the caller's control: none, or a few to addresses the
//! caller accepts. Each answer is read whole (up to `MAX_BODY`) before the
//! call returns and wiped when dropped, as VK's answers carry tokens.
use std::{
    io::{self, Read},
    time::Duration,
};

use reqwest::{
    Method, StatusCode, Url,
    header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, LOCATION},
};
use zeroize::Zeroizing;

/// No answer from VK is anywhere near this; more is cut off.
const MAX_BODY: usize = 64 * 1024 * 1024;
/// Redirects followed at most.
const MAX_REDIRECTS: usize = 5;

/// Why a request failed: only its kind, never an address.
#[derive(Debug)]
pub struct Error {
    timeout: bool,
    connect: bool,
    held: bool,
}

impl Error {
    fn other() -> Self {
        Self {
            timeout: false,
            connect: false,
            held: false,
        }
    }
    fn from_reqwest(error: &reqwest::Error) -> Self {
        Self {
            timeout: error.is_timeout(),
            connect: error.is_connect(),
            held: false,
        }
    }
    /// A request the app did not send: VK asked it to wait.
    pub fn held() -> Self {
        Self {
            held: true,
            ..Self::other()
        }
    }
    pub fn is_held(&self) -> bool {
        self.held
    }
    pub fn is_timeout(&self) -> bool {
        self.timeout
    }
    pub fn is_connect(&self) -> bool {
        self.connect
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(if self.held {
            "held back"
        } else if self.timeout {
            "timed out"
        } else if self.connect {
            "could not connect"
        } else {
            "request failed"
        })
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// Which redirects a client follows itself.
#[derive(Clone, Copy)]
pub enum Redirects {
    /// None: the caller reads each 3xx answer.
    None,
    /// Up to five, to addresses `allowed` accepts; another is returned as is.
    Follow(fn(&Url) -> bool),
}

pub struct ClientBuilder {
    timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
    redirects: Redirects,
}

impl ClientBuilder {
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = Some(timeout);
        self
    }
    pub fn redirects(mut self, redirects: Redirects) -> Self {
        self.redirects = redirects;
        self
    }
    pub fn build(self) -> Result<Client> {
        let mut builder = reqwest::blocking::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(self.timeout);
        if let Some(timeout) = self.connect_timeout {
            builder = builder.connect_timeout(timeout);
        }
        let inner = builder
            .build()
            .map_err(|error| Error::from_reqwest(&error))?;
        Ok(Client {
            inner,
            redirects: self.redirects,
        })
    }
}

#[derive(Clone)]
pub struct Client {
    inner: reqwest::blocking::Client,
    redirects: Redirects,
}

/// An address given as text or already parsed.
pub trait IntoTarget {
    fn into_target(self) -> Result<Url>;
}

impl IntoTarget for Url {
    fn into_target(self) -> Result<Url> {
        Ok(self)
    }
}

impl IntoTarget for &Url {
    fn into_target(self) -> Result<Url> {
        Ok(self.clone())
    }
}

impl IntoTarget for &str {
    fn into_target(self) -> Result<Url> {
        Url::parse(self).map_err(|_| Error::other())
    }
}

impl IntoTarget for String {
    fn into_target(self) -> Result<Url> {
        self.as_str().into_target()
    }
}

impl IntoTarget for &String {
    fn into_target(self) -> Result<Url> {
        self.as_str().into_target()
    }
}

impl Client {
    pub fn builder() -> ClientBuilder {
        ClientBuilder {
            timeout: None,
            connect_timeout: None,
            redirects: Redirects::None,
        }
    }
    pub fn get(&self, url: impl IntoTarget) -> RequestBuilder {
        self.request(Method::GET, url)
    }
    pub fn post(&self, url: impl IntoTarget) -> RequestBuilder {
        self.request(Method::POST, url)
    }
    fn request(&self, method: Method, url: impl IntoTarget) -> RequestBuilder {
        RequestBuilder {
            client: self.clone(),
            method,
            url: url.into_target(),
            headers: HeaderMap::new(),
            body: None,
            invalid: false,
        }
    }
}

pub struct RequestBuilder {
    client: Client,
    method: Method,
    url: Result<Url>,
    headers: HeaderMap,
    body: Option<Zeroizing<Vec<u8>>>,
    /// A header or parameter that could not be encoded: the request fails.
    invalid: bool,
}

impl RequestBuilder {
    pub fn header<K, V>(mut self, name: K, value: V) -> Self
    where
        HeaderName: TryFrom<K>,
        HeaderValue: TryFrom<V>,
    {
        match (HeaderName::try_from(name), HeaderValue::try_from(value)) {
            (Ok(name), Ok(value)) => {
                self.headers.append(name, value);
            }
            _ => self.invalid = true,
        }
        self
    }

    /// Adds `parameters` to the address's query.
    pub fn query<T: serde::Serialize + ?Sized>(mut self, parameters: &T) -> Self {
        match (&mut self.url, serde_urlencoded::to_string(parameters)) {
            (Ok(url), Ok(encoded)) if !encoded.is_empty() => {
                let query = match url.query() {
                    Some(existing) if !existing.is_empty() => format!("{existing}&{encoded}"),
                    _ => encoded,
                };
                url.set_query(Some(&query));
            }
            (_, Ok(_)) => {}
            (_, Err(_)) => self.invalid = true,
        }
        self
    }

    /// An `application/x-www-form-urlencoded` body.
    pub fn form<T: serde::Serialize + ?Sized>(mut self, form: &T) -> Self {
        match serde_urlencoded::to_string(form) {
            Ok(body) => {
                self.headers.insert(
                    CONTENT_TYPE,
                    HeaderValue::from_static("application/x-www-form-urlencoded"),
                );
                self.body = Some(Zeroizing::new(body.into_bytes()));
            }
            Err(_) => self.invalid = true,
        }
        self
    }

    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = Some(Zeroizing::new(body.into()));
        self
    }

    /// Sends it and logs the request's kind, status and time (never the
    /// address), as `diagnostics::SendLogged` does for other clients.
    pub fn send_logged(self, component: &str, what: &str) -> Result<Response> {
        let started = std::time::Instant::now();
        let result = self.send();
        if crate::diagnostics::enabled() {
            let outcome = match &result {
                Ok(response) => format!("status={}", response.status().as_u16()),
                Err(error) if error.is_timeout() => "timed out".into(),
                Err(error) if error.is_connect() => "no connection".into(),
                Err(_) => "failed".into(),
            };
            crate::diagnostics::event(
                component,
                &format!("{what} {outcome} ms={}", started.elapsed().as_millis()),
            );
        }
        result
    }

    pub fn send(self) -> Result<Response> {
        if self.invalid {
            return Err(Error::other());
        }
        let Self {
            client,
            mut method,
            url,
            mut headers,
            mut body,
            ..
        } = self;
        let mut url = url?;
        let mut hops = 0;
        loop {
            let mut request = client
                .inner
                .request(method.clone(), url.as_str())
                .headers(headers.clone());
            if let Some(body) = &body {
                request = request.body(body.to_vec());
            }
            let mut response = request
                .send()
                .map_err(|error| Error::from_reqwest(&error))?;
            let status = response.status();
            if let Redirects::Follow(allowed) = client.redirects
                && status.is_redirection()
                && hops < MAX_REDIRECTS
                && let Some(next) = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|location| location.to_str().ok())
                    .and_then(|location| url.join(location).ok())
                && allowed(&next)
            {
                hops += 1;
                // As a browser: these become a GET without the body.
                if matches!(
                    status,
                    StatusCode::MOVED_PERMANENTLY | StatusCode::FOUND | StatusCode::SEE_OTHER
                ) {
                    method = Method::GET;
                    body = None;
                    headers.remove(CONTENT_TYPE);
                }
                url = next;
                continue;
            }
            let answer_headers = response.headers().clone();
            let mut bytes = Zeroizing::new(Vec::new());
            (&mut response)
                .take(MAX_BODY as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| Error::other())?;
            return Ok(Response {
                status,
                headers: answer_headers,
                body: bytes,
                read: 0,
            });
        }
    }
}

/// Connects to a well-known HTTPS site through this client and returns the
/// status: proof that its TLS and root certificates work on this system.
pub fn check_tls() -> Result<u16> {
    let client = Client::builder()
        .timeout(Duration::from_secs(20))
        .connect_timeout(Duration::from_secs(10))
        .build()?;
    client
        .get("https://github.com/")
        .send()
        .map(|response| response.status().as_u16())
}

/// A whole answer, read before the call returns. Its bytes are wiped when
/// it is dropped: VK's answers carry tokens.
pub struct Response {
    status: StatusCode,
    headers: HeaderMap,
    body: Zeroizing<Vec<u8>>,
    read: usize,
}

impl Response {
    pub fn status(&self) -> StatusCode {
        self.status
    }
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }
}

impl Read for Response {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let rest = &self.body[self.read..];
        let count = rest.len().min(buffer.len());
        buffer[..count].copy_from_slice(&rest[..count]);
        self.read += count;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_and_form_encode_like_a_browser_form() {
        let client = Client::builder().build().unwrap();
        let request = client
            .get("https://vk.ru/feed?x=1")
            .query(&[("a", "b c"), ("d", "é")])
            .form(&[("act", "reload_audio"), ("ids", "1_2,3_4")]);
        assert_eq!(
            request.url.as_ref().unwrap().query(),
            Some("x=1&a=b+c&d=%C3%A9")
        );
        assert_eq!(
            request.body.as_deref().map(Vec::as_slice),
            Some(&b"act=reload_audio&ids=1_2%2C3_4"[..])
        );
        assert_eq!(
            request.headers.get(CONTENT_TYPE).unwrap(),
            "application/x-www-form-urlencoded"
        );
        assert!(client.get("not an address").send().is_err());
        assert!(
            client
                .get("https://vk.ru/")
                .header("bad header", "x")
                .send()
                .is_err()
        );
    }

    #[test]
    fn a_response_reads_once_to_its_end() {
        let mut response = Response {
            status: StatusCode::OK,
            headers: HeaderMap::new(),
            body: Zeroizing::new(b"hello".to_vec()),
            read: 0,
        };
        let mut text = String::new();
        response.read_to_string(&mut text).unwrap();
        assert_eq!(text, "hello");
        assert_eq!(response.read(&mut [0; 4]).unwrap(), 0);
    }
}
