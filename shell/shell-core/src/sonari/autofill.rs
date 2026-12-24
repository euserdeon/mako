//! Sonari's own AutoFill, as a browser's: what was typed into forms, offered again under a field
//! of the same kind, and the user names and passwords sites were signed in with.
//!
//! The page only tells what a field is (its type, `autocomplete`, name and label) and what was
//! typed; what a field is for is decided here. The window keeps the whole store sealed with the
//! Windows account (DPAPI): this is the plain model, and it never leaves the machine.

use serde::{Deserialize, Serialize};

/// Typed entries kept at most; the least used and oldest go first.
pub const MOST_ENTRIES: usize = 2_000;
/// Saved sign-ins kept at most.
pub const MOST_LOGINS: usize = 5_000;
/// A value longer than this is not a form entry worth offering again.
pub const LONGEST_VALUE: usize = 200;
/// Lines of typed entries a field offers at most.
pub const MOST_OFFERED: usize = 6;

/// What a field is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FieldKind {
    /// The name a site knows its user by (an e-mail or a user name) in a sign-in form.
    Username,
    CurrentPassword,
    NewPassword,
    Email,
    Phone,
    Name,
    GivenName,
    FamilyName,
    Organization,
    Street,
    City,
    PostalCode,
    Country,
    /// Never kept nor offered: one-time codes and payment cards.
    Secret,
    /// Anything else that takes text, kept under its own name.
    Other,
}

impl FieldKind {
    /// Where its entries are kept: a kind shares them across every site, `Other` by field name.
    fn key(self, name: &str) -> Option<String> {
        let kind = match self {
            Self::Email => "email",
            Self::Phone => "tel",
            Self::Name => "name",
            Self::GivenName => "given-name",
            Self::FamilyName => "family-name",
            Self::Organization => "organization",
            Self::Street => "street-address",
            Self::City => "address-level2",
            Self::PostalCode => "postal-code",
            Self::Country => "country",
            Self::Username => "username",
            Self::Other => {
                let name = name.trim().to_lowercase();
                return (!name.is_empty() && name.len() <= 64).then(|| format!("field:{name}"));
            }
            Self::CurrentPassword | Self::NewPassword | Self::Secret => return None,
        };
        Some(kind.to_string())
    }

    pub const fn is_password(self) -> bool {
        matches!(self, Self::CurrentPassword | Self::NewPassword)
    }
}

/// What the page says about a field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Field {
    /// Its `type` (`text`, `email`, `password`…), lower case.
    pub input_type: String,
    /// Its `autocomplete`, lower case.
    pub autocomplete: String,
    /// Its `name`, else its `id`.
    pub name: String,
    /// Its label, placeholder or `aria-label`, for the words that say what it is.
    pub label: String,
    /// The form it is in has a password field.
    pub beside_password: bool,
}

impl Field {
    /// The site asked browsers not to keep what is typed here (`autocomplete="off"`).
    pub fn keeps_nothing(&self) -> bool {
        self.autocomplete.split_whitespace().any(|t| t == "off")
    }

    /// The field offers a passkey too (`autocomplete="… webauthn"`).
    pub fn takes_passkey(&self) -> bool {
        self.autocomplete.split_whitespace().any(|t| t == "webauthn")
    }
}

/// What `field` is for: its `autocomplete` first, then its type, then the words it is named with.
pub fn classify(field: &Field) -> FieldKind {
    for token in field.autocomplete.split_whitespace() {
        let kind = match token {
            "username" => FieldKind::Username,
            "current-password" => FieldKind::CurrentPassword,
            "new-password" => FieldKind::NewPassword,
            "email" => {
                if field.beside_password {
                    FieldKind::Username
                } else {
                    FieldKind::Email
                }
            }
            "tel" | "tel-national" | "tel-local" => FieldKind::Phone,
            "name" => FieldKind::Name,
            "given-name" => FieldKind::GivenName,
            "family-name" => FieldKind::FamilyName,
            "organization" => FieldKind::Organization,
            "street-address" | "address-line1" | "address-line2" => FieldKind::Street,
            "address-level2" => FieldKind::City,
            "postal-code" => FieldKind::PostalCode,
            "country" | "country-name" => FieldKind::Country,
            "one-time-code" => FieldKind::Secret,
            t if t.starts_with("cc-") => FieldKind::Secret,
            _ => continue,
        };
        return kind;
    }
    if field.input_type == "password" {
        return if words(field, &["new", "nova", "novo", "confirm", "repeat", "repita"]) {
            FieldKind::NewPassword
        } else {
            FieldKind::CurrentPassword
        };
    }
    if words(field, &["otp", "one-time", "2fa", "verification code", "código de verificação", "card", "cartão", "cvv", "cvc"]) {
        return FieldKind::Secret;
    }
    let says_email = field.input_type == "email" || words(field, &["email", "e-mail", "correo"]);
    let says_user = words(field, &["user", "login", "usuário", "usuario", "account", "conta", "identifier"]);
    if field.beside_password && (says_email || says_user || field.takes_passkey()) {
        return FieldKind::Username;
    }
    if field.takes_passkey() {
        return FieldKind::Username;
    }
    if says_email {
        return FieldKind::Email;
    }
    if field.input_type == "tel" || words(field, &["phone", "telefone", "celular", "mobile"]) {
        return FieldKind::Phone;
    }
    if words(field, &["first name", "firstname", "first_name", "given", "primeiro nome"]) {
        return FieldKind::GivenName;
    }
    if words(field, &["last name", "lastname", "last_name", "surname", "family", "sobrenome"]) {
        return FieldKind::FamilyName;
    }
    if words(field, &["full name", "fullname", "nome completo", "your name", "seu nome"]) || field.name == "name" || field.name == "nome" {
        return FieldKind::Name;
    }
    if words(field, &["zip", "postal", "cep"]) {
        return FieldKind::PostalCode;
    }
    FieldKind::Other
}

fn words(field: &Field, any: &[&str]) -> bool {
    let name = field.name.to_lowercase();
    let label = field.label.to_lowercase();
    any.iter().any(|w| name.contains(w) || label.contains(w))
}

/// Whether `value` is worth keeping for `kind`: never a card number, a code, or anything long.
pub fn worth_keeping(kind: FieldKind, value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > LONGEST_VALUE || kind == FieldKind::Secret || kind.is_password() {
        return false;
    }
    !looks_like_card(value)
}

/// 13 to 19 digits (spaces and dashes aside) that pass the Luhn check.
fn looks_like_card(value: &str) -> bool {
    if !value.chars().all(|c| c.is_ascii_digit() || c == ' ' || c == '-') {
        return false;
    }
    let digits: Vec<u32> = value.chars().filter_map(|c| c.to_digit(10)).collect();
    if !(13..=19).contains(&digits.len()) {
        return false;
    }
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(n, &d)| if n % 2 == 1 { if d * 2 > 9 { d * 2 - 9 } else { d * 2 } } else { d })
        .sum();
    sum.is_multiple_of(10)
}

/// Something typed into a field of a kind (or of a name).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub uses: u32,
    /// Seconds since 1970.
    #[serde(default)]
    pub last: i64,
}

/// A user name and password a site was signed in with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    /// `https://host[:port]`.
    pub origin: String,
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub uses: u32,
    #[serde(default)]
    pub last: i64,
}

/// Everything AutoFill keeps.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoFillStore {
    #[serde(default)]
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub logins: Vec<Login>,
    /// Sites the user said never to save a password for.
    #[serde(default)]
    pub never: Vec<String>,
    /// The engine's own entries were brought in (once).
    #[serde(default)]
    pub engine_imported: bool,
}

/// A line under a field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offer {
    /// A saved sign-in (by its place in [`AutoFillStore::logins`]).
    Login { index: usize, username: String },
    /// Something typed before.
    Entry { key: String, value: String },
    /// A passkey, through Windows' own dialog.
    Passkey,
}

/// What a password the page sent should become.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasswordOutcome {
    /// Already saved as it is: only its use is counted.
    Known,
    /// Not to be asked about (the site is on the never list, or there is nothing to save).
    Ignore,
    /// A new sign-in to offer saving.
    Save,
    /// A saved user name with another password: offer to update it.
    Update,
}

/// The origin (`scheme://host[:port]`) of `url`, lower case; none for anything but HTTP(S).
pub fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h).to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let host = match (scheme.as_str(), host.strip_suffix(":443"), host.strip_suffix(":80")) {
        ("https", Some(bare), _) | ("http", _, Some(bare)) => bare.to_string(),
        _ => host,
    };
    Some(format!("{scheme}://{host}"))
}

/// The host of an origin, for people: no scheme, no `www.`.
pub fn site_of(origin: &str) -> &str {
    let host = origin.split_once("://").map_or(origin, |(_, h)| h);
    host.strip_prefix("www.").unwrap_or(host)
}

fn same_site(a: &str, b: &str) -> bool {
    a == b || site_of(a) == site_of(b) && a.split("://").next() == b.split("://").next()
}

impl AutoFillStore {
    /// Reads a store as saved; anything unreadable is an empty one.
    pub fn from_json(text: &str) -> Self {
        let mut store: Self = serde_json::from_str(text).unwrap_or_default();
        store.sanitize();
        store
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Drops what could not have been saved and keeps each list within its size.
    pub fn sanitize(&mut self) {
        self.entries.retain(|e| !e.key.is_empty() && !e.value.trim().is_empty() && e.value.chars().count() <= LONGEST_VALUE);
        self.logins.retain(|l| origin_of(&l.origin).as_deref() == Some(l.origin.as_str()) && !l.password.is_empty());
        self.never.retain(|o| origin_of(o).as_deref() == Some(o.as_str()));
        self.never.dedup();
        trim(&mut self.entries, MOST_ENTRIES, |e| (e.uses, e.last));
        trim(&mut self.logins, MOST_LOGINS, |l| (l.uses, l.last));
    }

    /// What to offer under a field of `kind` named `name` on `origin`, for what is `typed` in
    /// it so far. Saved sign-ins (when `passwords`) come first, then entries (when `forms`),
    /// then the passkey line when the page waits for one.
    #[allow(clippy::too_many_arguments)]
    pub fn offers(
        &self,
        kind: FieldKind,
        name: &str,
        origin: &str,
        typed: &str,
        passwords: bool,
        forms: bool,
        passkey: bool,
    ) -> Vec<Offer> {
        let typed = typed.trim().to_lowercase();
        let mut out = Vec::new();
        let sign_in = matches!(kind, FieldKind::Username | FieldKind::CurrentPassword);
        if passwords && sign_in {
            let mut logins: Vec<(usize, &Login)> = self
                .logins
                .iter()
                .enumerate()
                .filter(|(_, l)| same_site(&l.origin, origin))
                .filter(|(_, l)| kind == FieldKind::CurrentPassword || l.username.to_lowercase().starts_with(&typed))
                .collect();
            logins.sort_by_key(|(_, l)| std::cmp::Reverse((l.uses, l.last)));
            out.extend(logins.into_iter().map(|(index, l)| Offer::Login {
                index,
                username: l.username.clone(),
            }));
        }
        if forms && kind != FieldKind::CurrentPassword {
            // A user name field also offers what was typed as an e-mail anywhere.
            let keys: Vec<String> = match kind {
                FieldKind::Username => vec!["username".to_string(), "email".to_string()],
                _ => kind.key(name).into_iter().collect(),
            };
            let mut entries: Vec<&Entry> = self
                .entries
                .iter()
                .filter(|e| keys.contains(&e.key))
                .filter(|e| {
                    let value = e.value.to_lowercase();
                    value.starts_with(&typed) && value != typed
                })
                .filter(|e| !out.iter().any(|o| matches!(o, Offer::Login { username, .. } if username.eq_ignore_ascii_case(&e.value))))
                .collect();
            entries.sort_by_key(|e| std::cmp::Reverse((e.uses, e.last)));
            let mut seen: Vec<String> = Vec::new();
            for e in entries {
                let lower = e.value.to_lowercase();
                if seen.contains(&lower) {
                    continue;
                }
                seen.push(lower);
                out.push(Offer::Entry {
                    key: e.key.clone(),
                    value: e.value.clone(),
                });
                if seen.len() == MOST_OFFERED {
                    break;
                }
            }
        }
        if passkey && passwords {
            out.push(Offer::Passkey);
        }
        out
    }

    /// Keeps what was typed into a field of `kind` named `name`; true when something changed.
    pub fn remember(&mut self, kind: FieldKind, name: &str, value: &str, now: i64) -> bool {
        if !worth_keeping(kind, value) {
            return false;
        }
        let Some(key) = kind.key(name) else {
            return false;
        };
        let value = value.trim();
        match self.entries.iter_mut().find(|e| e.key == key && e.value == value) {
            Some(entry) => {
                entry.uses = entry.uses.saturating_add(1);
                entry.last = now;
            }
            None => self.entries.push(Entry {
                key,
                value: value.to_string(),
                uses: 1,
                last: now,
            }),
        }
        trim(&mut self.entries, MOST_ENTRIES, |e| (e.uses, e.last));
        true
    }

    /// Forgets one offered entry (Shift and Delete on its line).
    pub fn forget_entry(&mut self, key: &str, value: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| !(e.key == key && e.value == value));
        self.entries.len() != before
    }

    /// What a password just sent on `origin` for `username` should become.
    pub fn password_outcome(&self, origin: &str, username: &str, password: &str) -> PasswordOutcome {
        if password.is_empty() || self.never.iter().any(|o| o == origin) {
            return PasswordOutcome::Ignore;
        }
        match self.logins.iter().find(|l| l.origin == origin && l.username == username) {
            Some(l) if l.password == password => PasswordOutcome::Known,
            Some(_) => PasswordOutcome::Update,
            None => PasswordOutcome::Save,
        }
    }

    /// Saves (or updates) a sign-in.
    pub fn save_login(&mut self, origin: &str, username: &str, password: &str, now: i64) {
        match self.logins.iter_mut().find(|l| l.origin == origin && l.username == username) {
            Some(l) => {
                l.password = password.to_string();
                l.last = now;
            }
            None => self.logins.push(Login {
                origin: origin.to_string(),
                username: username.to_string(),
                password: password.to_string(),
                uses: 0,
                last: now,
            }),
        }
        trim(&mut self.logins, MOST_LOGINS, |l| (l.uses, l.last));
    }

    /// Counts a use of the saved sign-in for `origin` and `username`.
    pub fn used_login(&mut self, origin: &str, username: &str, now: i64) {
        if let Some(l) = self.logins.iter_mut().find(|l| l.origin == origin && l.username == username) {
            l.uses = l.uses.saturating_add(1);
            l.last = now;
        }
    }

    /// Never offers to save a password on `origin` again.
    pub fn never_for(&mut self, origin: &str) {
        if !self.never.iter().any(|o| o == origin) {
            self.never.push(origin.to_string());
        }
    }

    /// Brings in the engine's own typed entries (name, value, times used, last used), once.
    /// The engine keeps them by field name: an e-mail-looking value goes under the e-mail kind.
    pub fn import_engine(&mut self, rows: &[(String, String, u32, i64)]) {
        for (name, value, uses, last) in rows {
            let field = Field {
                name: name.clone(),
                ..Field::default()
            };
            let mut kind = classify(&field);
            if kind == FieldKind::Other && value.contains('@') && !value.contains(' ') {
                kind = FieldKind::Email;
            }
            if !worth_keeping(kind, value) {
                continue;
            }
            let Some(key) = kind.key(name) else {
                continue;
            };
            let value = value.trim();
            match self.entries.iter_mut().find(|e| e.key == key && e.value == value) {
                Some(e) => {
                    e.uses = e.uses.max(*uses);
                    e.last = e.last.max(*last);
                }
                None => self.entries.push(Entry {
                    key,
                    value: value.to_string(),
                    uses: (*uses).max(1),
                    last: *last,
                }),
            }
        }
        self.engine_imported = true;
        trim(&mut self.entries, MOST_ENTRIES, |e| (e.uses, e.last));
    }
}

/// Keeps the `most` items with the largest `rank`.
fn trim<T>(list: &mut Vec<T>, most: usize, rank: impl Fn(&T) -> (u32, i64)) {
    if list.len() > most {
        list.sort_by_key(|item| std::cmp::Reverse(rank(item)));
        list.truncate(most);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(input_type: &str, autocomplete: &str, name: &str, beside_password: bool) -> Field {
        Field {
            input_type: input_type.into(),
            autocomplete: autocomplete.into(),
            name: name.into(),
            label: String::new(),
            beside_password,
        }
    }

    #[test]
    fn a_field_is_known_by_its_autocomplete_then_its_type_then_its_words() {
        assert_eq!(classify(&field("text", "username webauthn", "", false)), FieldKind::Username);
        assert_eq!(classify(&field("email", "", "email", false)), FieldKind::Email);
        assert_eq!(classify(&field("email", "", "email", true)), FieldKind::Username, "beside a password it signs in");
        assert_eq!(classify(&field("password", "", "pass", false)), FieldKind::CurrentPassword);
        assert_eq!(classify(&field("password", "new-password", "", false)), FieldKind::NewPassword);
        assert_eq!(classify(&field("text", "one-time-code", "", false)), FieldKind::Secret);
        assert_eq!(classify(&field("text", "cc-number", "", false)), FieldKind::Secret);
        assert_eq!(classify(&field("tel", "", "", false)), FieldKind::Phone);
        assert_eq!(classify(&field("text", "", "cep", false)), FieldKind::PostalCode);
        assert_eq!(classify(&field("text", "", "city_q", false)), FieldKind::Other);
        let labelled = Field {
            label: "Celular".into(),
            ..field("text", "", "x1", false)
        };
        assert_eq!(classify(&labelled), FieldKind::Phone);
    }

    #[test]
    fn secrets_cards_and_long_text_are_never_kept() {
        assert!(!worth_keeping(FieldKind::Other, "4111 1111 1111 1111"), "a card number");
        assert!(worth_keeping(FieldKind::Other, "4111 1111 1111 1112"), "digits that are no card");
        assert!(!worth_keeping(FieldKind::Secret, "123456"));
        assert!(!worth_keeping(FieldKind::CurrentPassword, "hunter2"));
        assert!(!worth_keeping(FieldKind::Email, "   "));
        assert!(!worth_keeping(FieldKind::Other, &"x".repeat(LONGEST_VALUE + 1)));
    }

    #[test]
    fn typed_entries_come_back_under_fields_of_the_same_kind_on_any_site() {
        let mut store = AutoFillStore::default();
        assert!(store.remember(FieldKind::Email, "mail", "ana@example.com", 10));
        assert!(store.remember(FieldKind::Email, "e", "ana@example.com", 20));
        store.remember(FieldKind::Email, "e", "bia@example.com", 30);
        store.remember(FieldKind::Other, "Cidade", "Recife", 5);
        assert!(!store.remember(FieldKind::Secret, "otp", "123456", 5));
        let offers = store.offers(FieldKind::Email, "whatever", "https://b.example", "", true, true, false);
        assert_eq!(
            offers,
            vec![
                Offer::Entry { key: "email".into(), value: "ana@example.com".into() },
                Offer::Entry { key: "email".into(), value: "bia@example.com".into() },
            ],
            "the most used first"
        );
        let typed = store.offers(FieldKind::Email, "", "https://b.example", "BI", true, true, false);
        assert_eq!(typed.len(), 1, "what was typed narrows the list, in any case");
        let same = store.offers(FieldKind::Email, "", "https://b.example", "bia@example.com", true, true, false);
        assert!(same.is_empty(), "nothing to offer when it is already typed");
        let other = store.offers(FieldKind::Other, "cidade", "https://c.example", "", true, true, false);
        assert_eq!(other.len(), 1, "a field without a kind goes by its name");
        assert!(store.offers(FieldKind::Email, "", "https://b.example", "", true, false, false).is_empty(), "Other forms off");
    }

    #[test]
    fn a_sign_in_field_offers_the_sites_logins_then_entries_then_a_passkey() {
        let mut store = AutoFillStore::default();
        store.save_login("https://site.example", "ana", "s3cret", 1);
        store.save_login("https://other.example", "bob", "x", 1);
        store.remember(FieldKind::Email, "email", "ana@example.com", 1);
        let offers = store.offers(FieldKind::Username, "", "https://site.example", "", true, true, true);
        assert_eq!(
            offers,
            vec![
                Offer::Login { index: 0, username: "ana".into() },
                Offer::Entry { key: "email".into(), value: "ana@example.com".into() },
                Offer::Passkey,
            ]
        );
        let www = store.offers(FieldKind::CurrentPassword, "", "https://www.site.example", "zzz", true, true, false);
        assert_eq!(www, vec![Offer::Login { index: 0, username: "ana".into() }], "www. is the same site; a password field lists them all");
        let off = store.offers(FieldKind::Username, "", "https://site.example", "", false, true, true);
        assert!(off.iter().all(|o| matches!(o, Offer::Entry { .. })), "passwords off: no logins, no passkey");
    }

    #[test]
    fn a_password_sent_is_saved_updated_known_or_never_asked_for() {
        let mut store = AutoFillStore::default();
        let site = "https://site.example";
        assert_eq!(store.password_outcome(site, "ana", "a"), PasswordOutcome::Save);
        store.save_login(site, "ana", "a", 1);
        assert_eq!(store.password_outcome(site, "ana", "a"), PasswordOutcome::Known);
        assert_eq!(store.password_outcome(site, "ana", "b"), PasswordOutcome::Update);
        store.save_login(site, "ana", "b", 2);
        assert_eq!(store.logins.len(), 1);
        assert_eq!(store.logins[0].password, "b");
        store.never_for("https://nope.example");
        assert_eq!(store.password_outcome("https://nope.example", "x", "y"), PasswordOutcome::Ignore);
        assert_eq!(store.password_outcome(site, "ana", ""), PasswordOutcome::Ignore);
    }

    #[test]
    fn the_store_survives_a_round_trip_and_an_old_or_broken_file() {
        let mut store = AutoFillStore::default();
        store.remember(FieldKind::Phone, "", "+55 81 99999-0000", 3);
        store.save_login("https://site.example", "ana", "pw", 4);
        store.never_for("https://nope.example");
        assert_eq!(AutoFillStore::from_json(&store.to_json()), store);
        assert_eq!(AutoFillStore::from_json("{\"entries\":[]}"), AutoFillStore::default());
        assert_eq!(AutoFillStore::from_json("not json"), AutoFillStore::default());
        let odd = r#"{"logins":[{"origin":"ftp://x","username":"a","password":"b"}],"entries":[{"key":"email","value":" "}]}"#;
        assert_eq!(AutoFillStore::from_json(odd), AutoFillStore::default(), "what could not have been saved is dropped");
    }

    #[test]
    fn the_engines_entries_come_in_once_under_their_kind() {
        let mut store = AutoFillStore::default();
        store.import_engine(&[
            ("identifier".into(), "ana@example.com".into(), 3, 100),
            ("cc-number".into(), "4111111111111111".into(), 1, 1),
            ("q".into(), "rust".into(), 2, 50),
        ]);
        assert!(store.engine_imported);
        assert_eq!(store.entries.len(), 2, "never a card");
        let offers = store.offers(FieldKind::Username, "", "https://x.example", "", true, true, false);
        assert_eq!(offers, vec![Offer::Entry { key: "email".into(), value: "ana@example.com".into() }]);
    }

    #[test]
    fn an_origin_is_scheme_host_and_port_only() {
        assert_eq!(origin_of("https://Character.AI/login?x=1").as_deref(), Some("https://character.ai"));
        assert_eq!(origin_of("https://a.example:443/").as_deref(), Some("https://a.example"));
        assert_eq!(origin_of("http://localhost:8602/").as_deref(), Some("http://localhost:8602"));
        assert_eq!(origin_of("https://user@a.example/"), Some("https://a.example".into()));
        assert_eq!(origin_of("file:///C:/x"), None);
        assert_eq!(site_of("https://www.a.example"), "a.example");
    }

    #[test]
    fn the_lists_keep_their_size() {
        let mut store = AutoFillStore::default();
        for n in 0..(MOST_ENTRIES + 10) {
            store.remember(FieldKind::Other, "f", &format!("v{n}"), n as i64);
        }
        assert_eq!(store.entries.len(), MOST_ENTRIES);
        assert!(store.entries.iter().all(|e| e.value != "v0"), "the oldest went first");
        assert!(store.forget_entry("field:f", &format!("v{}", MOST_ENTRIES + 9)));
    }
}
