//! Signing in with an account a site's identity provider already knows, as Chrome does it
//! (FedCM): the page asks, the browser finds the provider's accounts and shows them, and the one
//! picked is exchanged for a token the page gets. Google's "Sign in with Google" at the top of a
//! page is this.
//!
//! Sonari draws the account list itself. This is the protocol's plain part: reading the
//! provider's files, checking that every address stays on the provider, and writing what the
//! browser sends. The window does the asking.

use serde_json::Value;

use super::autofill::origin_of;

/// What a page asked for (`navigator.credentials.get({identity: …})`), first provider only.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub config_url: String,
    pub client_id: String,
    pub nonce: Option<String>,
    /// The provider's own extra parameters, as the page gave them (a JSON object).
    pub params: Option<Value>,
    pub fields: Option<Vec<String>>,
    pub login_hint: Option<String>,
    pub domain_hint: Option<String>,
    /// `signin`, `signup`, `use` or `continue`.
    pub context: String,
    /// `passive` (the page asked on its own) or `active` (a button was pressed).
    pub mode: String,
    /// `optional`, `required`, `silent` or `conditional`.
    pub mediation: String,
}

impl Request {
    /// Reads what the page's script sent; none when it is not one Sonari can answer.
    pub fn from_json(value: &Value) -> Option<Self> {
        let identity = value.get("identity")?;
        let provider = identity.get("providers")?.as_array()?.first()?;
        let text = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_string);
        let config_url = text(provider.get("configURL"))?;
        let client_id = text(provider.get("clientId"))?;
        Some(Self {
            config_url,
            client_id,
            nonce: text(provider.get("nonce")),
            params: provider.get("params").filter(|p| p.is_object()).cloned(),
            fields: provider
                .get("fields")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()),
            login_hint: text(provider.get("loginHint")),
            domain_hint: text(provider.get("domainHint")),
            context: text(identity.get("context")).unwrap_or_else(|| "signin".into()),
            mode: text(identity.get("mode")).unwrap_or_else(|| "passive".into()),
            mediation: text(value.get("mediation")).unwrap_or_else(|| "optional".into()),
        })
    }
}

/// An address the protocol may use: HTTPS, or plain HTTP on this machine alone.
pub fn trustworthy(url: &str) -> bool {
    let Some(origin) = origin_of(url) else {
        return false;
    };
    if origin.starts_with("https://") {
        return true;
    }
    let host = origin.trim_start_matches("http://");
    let host = host.rsplit_once(':').map_or(host, |(h, port)| if port.chars().all(|c| c.is_ascii_digit()) { h } else { host });
    matches!(host, "localhost" | "127.0.0.1" | "[::1]") || host.ends_with(".localhost")
}

/// `relative` resolved against `base` (an absolute URL).
pub fn resolve(base: &str, relative: &str) -> Option<String> {
    if relative.starts_with("https://") || relative.starts_with("http://") {
        return Some(relative.to_string());
    }
    if relative.starts_with("//") {
        let scheme = base.split("://").next()?;
        return Some(format!("{scheme}:{relative}"));
    }
    let origin = origin_of(base)?;
    if relative.starts_with('/') {
        return Some(format!("{origin}{relative}"));
    }
    let path = base.split_once("://")?.1;
    let path = path.find('/').map_or("/", |i| &path[i..]);
    let path = path.split(['?', '#']).next().unwrap_or("/");
    let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
    Some(format!("{origin}{dir}/{relative}"))
}

/// The site an origin belongs to (its registrable domain), as far as can be told without the
/// public suffix list: the last two labels, three under a two-letter country's `com.`, `co.`…
pub fn site_host(origin: &str) -> String {
    let host = origin.split_once("://").map_or(origin, |(_, h)| h);
    let bare = host.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map_or(host, |(h, _)| h);
    let labels: Vec<&str> = bare.split('.').collect();
    if labels.len() <= 2 || bare.parse::<std::net::Ipv4Addr>().is_ok() {
        return bare.to_string();
    }
    let n = labels.len();
    let second = labels[n - 2];
    let take = if labels[n - 1].len() == 2 && matches!(second, "com" | "co" | "net" | "org" | "gov" | "edu" | "ac" | "gob" | "or" | "ne" | "go") {
        3
    } else {
        2
    };
    labels[n - take..].join(".")
}

/// Where the provider says which of its files may be asked for: `/.well-known/web-identity` at
/// the root of its site (with the port, on this machine).
pub fn well_known_url(config_url: &str) -> Option<String> {
    let origin = origin_of(config_url)?;
    let scheme = origin.split("://").next()?;
    let host = origin.split_once("://")?.1;
    let site = if trustworthy(config_url) && scheme == "http" { host.to_string() } else { site_host(&origin) };
    Some(format!("{scheme}://{site}/.well-known/web-identity"))
}

/// Whether the provider's well-known file vouches for `config_url`: it lists it, or (as Chrome
/// allows since a provider may have several) it names the same accounts endpoint and login page
/// the configuration has. Google's does the latter.
pub fn well_known_allows(json: &str, config_url: &str, config: &Config) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(json) else {
        return false;
    };
    let listed = value
        .get("provider_urls")
        .and_then(Value::as_array)
        .is_some_and(|urls| urls.iter().filter_map(Value::as_str).any(|u| u == config_url));
    let text = |key: &str| value.get(key).and_then(Value::as_str);
    let same = |key: &str, ours: Option<&str>| text(key).and_then(|u| resolve(config_url, u)).as_deref() == ours && ours.is_some();
    listed || same("accounts_endpoint", Some(&config.accounts)) && same("login_url", config.login_url.as_deref())
}

/// The provider's configuration, every address resolved and on the provider's own origin.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    pub accounts: String,
    pub assertion: String,
    pub client_metadata: Option<String>,
    pub login_url: Option<String>,
    /// The provider's name, when it gives one.
    pub name: Option<String>,
    /// Its icon, the one nearest 32 px.
    pub icon: Option<String>,
    /// Only accounts with this label are for this configuration (`accounts.include`).
    pub label: Option<String>,
}

pub fn parse_config(json: &str, config_url: &str) -> Option<Config> {
    let value: Value = serde_json::from_str(json).ok()?;
    let origin = origin_of(config_url)?;
    let on_provider = |key: &str| -> Option<String> {
        let url = resolve(config_url, value.get(key)?.as_str()?)?;
        (origin_of(&url).as_deref() == Some(origin.as_str())).then_some(url)
    };
    let branding = value.get("branding");
    let icon = branding
        .and_then(|b| b.get("icons"))
        .and_then(Value::as_array)
        .and_then(|icons| {
            icons
                .iter()
                .filter_map(|i| Some((i.get("url")?.as_str()?, i.get("size").and_then(Value::as_u64).unwrap_or(32))))
                .min_by_key(|(_, size)| size.abs_diff(32))
                .and_then(|(url, _)| resolve(config_url, url))
        })
        .filter(|url| url.starts_with("https://") || trustworthy(url));
    Some(Config {
        accounts: on_provider("accounts_endpoint")?,
        assertion: on_provider("id_assertion_endpoint")?,
        client_metadata: on_provider("client_metadata_endpoint"),
        login_url: on_provider("login_url"),
        name: branding.and_then(|b| b.get("name")).and_then(Value::as_str).map(str::to_string),
        icon,
        label: value
            .get("accounts")
            .and_then(|a| a.get("include"))
            .or_else(|| value.get("account_label"))
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

/// One of the provider's accounts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub email: String,
    pub given_name: Option<String>,
    pub picture: Option<String>,
    /// The site has seen this account before: no need to say what it will learn.
    pub returning: bool,
    pub login_hints: Vec<String>,
    pub domain_hints: Vec<String>,
    pub labels: Vec<String>,
}

/// The accounts the provider lists: those with the configuration's `label` when it has one, and
/// those `request` hints at alone when it hints.
pub fn parse_accounts(json: &str, request: &Request, label: Option<&str>) -> Vec<Account> {
    let Ok(value) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let strings = |v: Option<&Value>| -> Vec<String> {
        v.and_then(Value::as_array).map_or_else(Vec::new, |a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
    };
    let list = value.get("accounts").and_then(Value::as_array).cloned().unwrap_or_default();
    list.iter()
        .filter_map(|a| {
            let text = |key: &str| a.get(key).and_then(Value::as_str).map(str::to_string);
            let id = text("id")?;
            let email = text("email").unwrap_or_default();
            let name = text("name").unwrap_or_else(|| email.clone());
            if name.is_empty() {
                return None;
            }
            Some(Account {
                id,
                given_name: text("given_name"),
                picture: text("picture").filter(|p| p.starts_with("https://") || trustworthy(p)),
                returning: strings(a.get("approved_clients")).contains(&request.client_id),
                login_hints: strings(a.get("login_hints")),
                domain_hints: strings(a.get("domain_hints")),
                labels: [strings(a.get("label_hints")), strings(a.get("labels"))].concat(),
                name,
                email,
            })
        })
        .filter(|a| label.is_none_or(|l| a.labels.iter().any(|x| x == l)))
        .filter(|a| request.login_hint.as_ref().is_none_or(|h| a.login_hints.contains(h) || &a.email == h))
        .filter(|a| request.domain_hint.as_ref().is_none_or(|h| a.domain_hints.contains(h) || (h == "any" && !a.domain_hints.is_empty())))
        .collect()
}

/// `text` as a form's value (`application/x-www-form-urlencoded`).
pub fn form_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'*' => out.push(char::from(byte)),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// What the browser posts to the provider for `account`: Chrome's fields, in Chrome's order.
pub fn assertion_body(request: &Request, account: &Account, disclosure_shown: bool) -> String {
    let mut parts: Vec<(String, String)> = vec![("client_id".into(), request.client_id.clone())];
    if let Some(nonce) = &request.nonce {
        parts.push(("nonce".into(), nonce.clone()));
    }
    parts.push(("account_id".into(), account.id.clone()));
    parts.push(("disclosure_text_shown".into(), disclosure_shown.to_string()));
    parts.push(("is_auto_selected".into(), "false".into()));
    parts.push(("mode".into(), request.mode.clone()));
    let fields = request.fields.clone().unwrap_or_else(|| vec!["name".into(), "email".into(), "picture".into()]);
    if !fields.is_empty() {
        parts.push(("fields".into(), fields.join(",")));
        if disclosure_shown {
            parts.push(("disclosure_shown_for".into(), fields.join(",")));
        }
    }
    if let Some(params) = &request.params {
        parts.push(("params".into(), params.to_string()));
    }
    parts
        .iter()
        .map(|(k, v)| format!("{}={}", form_escape(k), form_escape(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// The provider's answer to the assertion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Assertion {
    Token(String),
    /// The provider wants a page of its own shown first.
    ContinueOn(String),
    Refused,
}

pub fn parse_assertion(json: &str) -> Assertion {
    let Ok(value) = serde_json::from_str::<Value>(json) else {
        return Assertion::Refused;
    };
    if let Some(token) = value.get("token").and_then(Value::as_str) {
        return Assertion::Token(token.to_string());
    }
    if let Some(url) = value.get("continue_on").and_then(Value::as_str) {
        return Assertion::ContinueOn(url.to_string());
    }
    Assertion::Refused
}

/// The site's terms and privacy policy, from the provider's client metadata.
pub fn parse_client_metadata(json: &str) -> (Option<String>, Option<String>) {
    let Ok(value) = serde_json::from_str::<Value>(json) else {
        return (None, None);
    };
    let link = |key: &str| value.get(key).and_then(Value::as_str).filter(|u| u.starts_with("https://") || trustworthy(u)).map(str::to_string);
    (link("privacy_policy_url"), link("terms_of_service_url"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn google_like() -> Request {
        let page = serde_json::json!({
            "mediation": "optional",
            "identity": {
                "context": "signin",
                "mode": "passive",
                "providers": [{
                    "configURL": "https://accounts.google.com/gsi/fedcm/config/passive.json",
                    "clientId": "123.apps.googleusercontent.com",
                    "nonce": "n1",
                    "params": {"response_type": "id_token", "scope": "email profile"},
                    "fields": ["name", "email", "picture"]
                }]
            }
        });
        Request::from_json(&page).unwrap()
    }

    #[test]
    fn a_pages_request_is_read_with_the_protocols_defaults() {
        let r = google_like();
        assert_eq!(r.client_id, "123.apps.googleusercontent.com");
        assert_eq!(r.mode, "passive");
        assert_eq!(r.fields.as_deref(), Some(&["name".to_string(), "email".into(), "picture".into()][..]));
        let bare = serde_json::json!({"identity": {"providers": [{"configURL": "https://idp.example/c.json", "clientId": "c"}]}});
        let r = Request::from_json(&bare).unwrap();
        assert_eq!((r.context.as_str(), r.mode.as_str(), r.mediation.as_str()), ("signin", "passive", "optional"));
        assert!(Request::from_json(&serde_json::json!({"publicKey": {}})).is_none(), "not an identity request");
    }

    #[test]
    fn only_https_or_this_machine_is_trusted() {
        assert!(trustworthy("https://accounts.google.com/x"));
        assert!(trustworthy("http://localhost:8601/config.json"));
        assert!(trustworthy("http://127.0.0.1/x"));
        assert!(!trustworthy("http://evil.example/config.json"));
        assert!(!trustworthy("javascript:alert(1)"));
    }

    #[test]
    fn the_well_known_file_is_at_the_root_of_the_providers_site() {
        assert_eq!(well_known_url("https://accounts.google.com/gsi/fedcm.json").as_deref(), Some("https://google.com/.well-known/web-identity"));
        assert_eq!(well_known_url("https://login.idp.co.uk/c.json").as_deref(), Some("https://idp.co.uk/.well-known/web-identity"));
        assert_eq!(well_known_url("http://localhost:8601/config.json").as_deref(), Some("http://localhost:8601/.well-known/web-identity"));
        let config = Config {
            accounts: "https://a.example/accounts".into(),
            login_url: Some("https://a.example/login".into()),
            ..Config::default()
        };
        assert!(well_known_allows(r#"{"provider_urls":["https://a.example/c.json"]}"#, "https://a.example/c.json", &config));
        assert!(!well_known_allows(r#"{"provider_urls":["https://a.example/other.json"]}"#, "https://a.example/c.json", &config));
        let google_like = r#"{"provider_urls":["https://a.example/fedcm.json"],"accounts_endpoint":"https://a.example/accounts","login_url":"https://a.example/login"}"#;
        assert!(well_known_allows(google_like, "https://a.example/config/passive.json", &config), "same endpoints: another configuration of the provider");
        let elsewhere = Config { accounts: "https://a.example/list".into(), ..config.clone() };
        assert!(!well_known_allows(google_like, "https://a.example/config/passive.json", &elsewhere));
        assert!(!well_known_allows("nope", "https://a.example/c.json", &config));
    }

    #[test]
    fn every_endpoint_must_stay_on_the_provider() {
        let config = r#"{"accounts_endpoint":"/accounts","id_assertion_endpoint":"assert","client_metadata_endpoint":"https://idp.example/meta",
            "login_url":"https://elsewhere.example/login","branding":{"name":"IdP","icons":[{"url":"/i64.png","size":64},{"url":"/i32.png","size":32}]}}"#;
        let c = parse_config(config, "https://idp.example/fedcm/config.json").unwrap();
        assert_eq!(c.accounts, "https://idp.example/accounts");
        assert_eq!(c.assertion, "https://idp.example/fedcm/assert");
        assert_eq!(c.client_metadata.as_deref(), Some("https://idp.example/meta"));
        assert_eq!(c.login_url, None, "a login page elsewhere is not taken");
        assert_eq!(c.icon.as_deref(), Some("https://idp.example/i32.png"));
        let stolen = r#"{"accounts_endpoint":"https://accounts.google.com/list","id_assertion_endpoint":"/a"}"#;
        assert_eq!(parse_config(stolen, "https://evil.example/c.json"), None, "another provider's cookies are never sent");
    }

    #[test]
    fn accounts_are_listed_returning_ones_known_and_hints_obeyed() {
        let json = r#"{"accounts":[
            {"id":"1","name":"Ana Teste","email":"ana@example.com","given_name":"Ana","picture":"https://p.example/a.png","approved_clients":["123.apps.googleusercontent.com"],"login_hints":["ana@example.com"]},
            {"id":"2","email":"bob@example.com","picture":"http://plain.example/b.png"},
            {"name":"no id"}]}"#;
        let mut r = google_like();
        let all = parse_accounts(json, &r, None);
        assert_eq!(all.len(), 2);
        assert!(all[0].returning && !all[1].returning);
        assert_eq!(all[1].name, "bob@example.com", "no name: the e-mail stands in");
        assert_eq!(all[1].picture, None, "a picture over plain HTTP is not fetched");
        r.login_hint = Some("ana@example.com".into());
        assert_eq!(parse_accounts(json, &r, None).len(), 1);
        assert!(parse_accounts("garbage", &r, None).is_empty());
        r.login_hint = None;
        let labelled = r#"{"accounts":[{"id":"1","name":"A","label_hints":["n"]},{"id":"2","name":"B"}]}"#;
        let only: Vec<String> = parse_accounts(labelled, &r, Some("n")).into_iter().map(|a| a.id).collect();
        assert_eq!(only, ["1"], "the configuration's label picks its accounts");
        let config = parse_config(r#"{"accounts_endpoint":"/a","id_assertion_endpoint":"/i","accounts":{"include":"n"}}"#, "https://idp.example/c.json").unwrap();
        assert_eq!(config.label.as_deref(), Some("n"));
    }

    #[test]
    fn the_assertion_is_posted_as_chrome_posts_it() {
        let r = google_like();
        let account = Account { id: "1002".into(), name: "B".into(), ..Account::default() };
        assert_eq!(
            assertion_body(&r, &account, true),
            "client_id=123.apps.googleusercontent.com&nonce=n1&account_id=1002&disclosure_text_shown=true&is_auto_selected=false&mode=passive\
             &fields=name%2Cemail%2Cpicture&disclosure_shown_for=name%2Cemail%2Cpicture\
             &params=%7B%22response_type%22%3A%22id_token%22%2C%22scope%22%3A%22email+profile%22%7D"
        );
        assert!(!assertion_body(&r, &account, false).contains("disclosure_shown_for"));
        assert_eq!(parse_assertion(r#"{"token":"abc"}"#), Assertion::Token("abc".into()));
        assert_eq!(parse_assertion(r#"{"continue_on":"https://idp.example/more"}"#), Assertion::ContinueOn("https://idp.example/more".into()));
        assert_eq!(parse_assertion(r#"{"error":{"code":"x"}}"#), Assertion::Refused);
    }

    #[test]
    fn relative_addresses_resolve_against_the_config() {
        assert_eq!(resolve("https://a.example/x/y.json", "z").as_deref(), Some("https://a.example/x/z"));
        assert_eq!(resolve("https://a.example/x/y.json", "/z").as_deref(), Some("https://a.example/z"));
        assert_eq!(resolve("https://a.example/x/y.json", "//b.example/z").as_deref(), Some("https://b.example/z"));
        assert_eq!(site_host("https://accounts.google.com"), "google.com");
        assert_eq!(site_host("http://localhost:8601"), "localhost");
        assert_eq!(
            parse_client_metadata(r#"{"privacy_policy_url":"https://s.example/p","terms_of_service_url":"http://s.example/t"}"#),
            (Some("https://s.example/p".into()), None)
        );
    }
}
