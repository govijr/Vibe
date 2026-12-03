//! Reading another browser's cookies, so you can bring the sites you're
//! signed in to into gx's browser panel (macOS). `cookie_import` is the
//! dialog.
//!
//! Only you can start an import: nothing here is reachable from a page or
//! from the agent's tools. Listing sites reads only their names and how many
//! cookies they have. Values are read, and the Keychain asked for the key to
//! them, once you've picked sites, and only for those. macOS asks you about
//! the Keychain itself, naming gx.
//!
//! The other browser's database is copied to a private folder first (the
//! browser may have it locked), read with macOS's own sqlite3, and the copy
//! deleted. Nothing is ever written to the other browser's files, and
//! cookie values never reach a log, a command line or gx's own files.

use std::{
    collections::{BTreeMap, HashSet},
    io::Write,
    net::IpAddr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::Value;
use sha2::{Digest, Sha256};

/// One person's profile in another browser.
#[derive(Clone, Debug)]
pub struct Profile {
    pub browser: &'static str,
    pub name: String,
    db: PathBuf,
    store: Store,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Store {
    /// Values are encrypted with a key kept in the Keychain under these names.
    Chromium { service: &'static str, account: &'static str },
    /// Values are plain.
    Firefox,
}

impl Profile {
    /// The Keychain item macOS will ask about, for browsers that use one.
    pub fn keychain_item(&self) -> Option<&'static str> {
        match self.store {
            Store::Chromium { service, .. } => Some(service),
            Store::Firefox => None,
        }
    }
}

/// A site with cookies: every host that belongs to one registered domain.
#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    pub name: String,
    pub cookies: u64,
    /// The hosts as the database spells them, some with a leading dot.
    hosts: Vec<String>,
}

#[derive(Clone, PartialEq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// With a leading dot for a cookie its subdomains share; without one it
    /// goes only to this exact host.
    pub domain: String,
    pub path: String,
    /// Unix seconds; None lasts until gx quits.
    pub expires: Option<i64>,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: Option<&'static str>,
}

/// What an import read, and how many cookies it had to leave out.
pub struct Found {
    pub cookies: Vec<Cookie>,
    pub skipped: usize,
}

// ---------- finding browsers ----------

/// (name, folder in Application Support, Keychain service, Keychain account)
const CHROMIUM: &[(&str, &str, &str, &str)] = &[
    ("Chrome", "Google/Chrome", "Chrome Safe Storage", "Chrome"),
    ("Arc", "Arc/User Data", "Arc Safe Storage", "Arc"),
    ("Brave", "BraveSoftware/Brave-Browser", "Brave Safe Storage", "Brave"),
    ("Edge", "Microsoft Edge", "Microsoft Edge Safe Storage", "Microsoft Edge"),
    ("Vivaldi", "Vivaldi", "Vivaldi Safe Storage", "Vivaldi"),
    ("Chromium", "Chromium", "Chromium Safe Storage", "Chromium"),
];

/// The browser profiles on this Mac that have cookies.
pub fn profiles() -> Vec<Profile> {
    crate::platform::home_dir().map(|h| profiles_in(&h.join("Library/Application Support"))).unwrap_or_default()
}

fn profiles_in(support: &Path) -> Vec<Profile> {
    let mut out = Vec::new();
    for &(browser, folder, service, account) in CHROMIUM {
        let root = support.join(folder);
        let names = std::fs::read_to_string(root.join("Local State")).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or_default();
        for dir in folders(&root) {
            // Newer versions keep it in Network.
            let Some(db) = ["Network/Cookies", "Cookies"].iter().map(|f| dir.join(f)).find(|f| f.is_file()) else { continue };
            let id = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let name = names["profile"]["info_cache"][&id]["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(&id).to_string();
            out.push(Profile { browser, name, db, store: Store::Chromium { service, account } });
        }
    }
    for dir in folders(&support.join("Firefox/Profiles")) {
        let db = dir.join("cookies.sqlite");
        if db.is_file() {
            let id = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
            // "x1y2z3.default-release": the part before the dot is random.
            let name = id.split_once('.').map_or(id.as_str(), |(_, n)| n).to_string();
            out.push(Profile { browser: "Firefox", name, db, store: Store::Firefox });
        }
    }
    out
}

fn folders(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    out.sort();
    out
}

// ---------- reading the database ----------

/// A private copy of a cookie database, deleted when dropped.
struct Copy {
    dir: PathBuf,
}

impl Copy {
    fn of(db: &Path) -> Result<Copy, String> {
        let dir = std::env::temp_dir().join(format!("gx-cookies-{:032x}", rand::random::<u128>()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir).map_err(|e| format!("Couldn't make a private folder: {e}"))?;
        let copy = Copy { dir };
        std::fs::copy(db, copy.db()).map_err(|e| match e.kind() {
            std::io::ErrorKind::PermissionDenied => "macOS didn't let Vibe read that browser's cookies. Check System Settings → Privacy & Security.".to_string(),
            _ => format!("Couldn't read that browser's cookies: {e}"),
        })?;
        // Changes the browser hasn't folded into the database yet.
        for end in ["-wal", "-journal"] {
            let mut from = db.as_os_str().to_owned();
            from.push(end);
            let from = PathBuf::from(from);
            if from.is_file() {
                std::fs::copy(&from, copy.dir.join(format!("db{end}"))).map_err(|e| format!("Couldn't read that browser's cookies: {e}"))?;
            }
        }
        Ok(copy)
    }

    fn db(&self) -> PathBuf {
        self.dir.join("db")
    }

    /// Run a query. It goes in through stdin, so the sites you picked never
    /// show up in the list of running programs.
    fn query(&self, sql: &str) -> Result<Vec<Value>, String> {
        let failed = |e: String| format!("Couldn't read the cookie database: {e}");
        let mut child = Command::new("/usr/bin/sqlite3")
            // No ~/.sqliterc: its settings could change what comes back.
            .args(["-batch", "-bail", "-json", "-init", "/dev/null"])
            .arg(self.db())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| failed(e.to_string()))?;
        // sqlite3 answers only once it has read the whole statement, so this
        // can't fill one pipe while it waits on the other. Dropping stdin ends it.
        let wrote = child.stdin.take().map(|mut input| input.write_all(sql.as_bytes()));
        let out = child.wait_with_output().map_err(|e| failed(e.to_string()))?;
        // Its error text can quote the data, so it's not passed on.
        if !out.status.success() || !matches!(wrote, Some(Ok(()))) {
            return Err("Couldn't read the cookie database. The browser may have been saving to it; try again.".into());
        }
        if out.stdout.iter().all(u8::is_ascii_whitespace) {
            return Ok(Vec::new());
        }
        serde_json::from_slice(&out.stdout).map_err(|_| failed("unexpected answer".into()))
    }

    /// Which rows can be brought over: not expired, and not tied to the
    /// site they were embedded in or (Firefox) to a container tab, which
    /// gx's browser couldn't keep apart.
    fn usable(&self, store: Store, now: i64) -> Result<String, String> {
        Ok(match store {
            Store::Chromium { .. } => {
                let mut sql = format!("(has_expires = 0 OR expires_utc > {})", (now + CHROMIUM_EPOCH) * 1_000_000);
                if !self.query("SELECT 1 AS x FROM pragma_table_info('cookies') WHERE name = 'top_frame_site_key';")?.is_empty() {
                    sql.push_str(" AND top_frame_site_key = ''");
                }
                sql
            }
            // Newer versions keep milliseconds.
            Store::Firefox => format!("originAttributes = '' AND (CASE WHEN expiry > {MILLIS} THEN expiry / 1000 ELSE expiry END) > {now}"),
        })
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Seconds from Chromium's epoch, 1601, to Unix's.
const CHROMIUM_EPOCH: i64 = 11_644_473_600;

/// A time past this is in milliseconds: in seconds it's the year 5138.
const MILLIS: i64 = 100_000_000_000;

fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// The site a cookie's host belongs to: "example.co.uk" for
/// ".www.example.co.uk", and the host itself for an IP address, localhost,
/// or a shared domain such as github.io.
pub fn site_of(host: &str) -> String {
    let host = host.trim_start_matches('.').trim_end_matches('.').to_ascii_lowercase();
    if host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok() {
        return host;
    }
    #[cfg(target_os = "macos")]
    if let Some(site) = psl::domain_str(&host) {
        return site.to_string();
    }
    host
}

/// The sites in a profile, by name. Reads no cookie names or values, and
/// doesn't need the Keychain.
pub fn sites(profile: &Profile) -> Result<Vec<Site>, String> {
    let copy = Copy::of(&profile.db)?;
    let usable = copy.usable(profile.store, unix_now())?;
    let (table, host) = match profile.store {
        Store::Chromium { .. } => ("cookies", "host_key"),
        Store::Firefox => ("moz_cookies", "host"),
    };
    let rows = copy.query(&format!("SELECT {host} AS host, COUNT(*) AS n FROM {table} WHERE {usable} GROUP BY {host};"))?;
    let mut sites: BTreeMap<String, Site> = BTreeMap::new();
    for row in rows {
        let (Some(host), Some(n)) = (row["host"].as_str().filter(|h| !h.is_empty()), row["n"].as_u64()) else { continue };
        let name = site_of(host);
        let site = sites.entry(name.clone()).or_insert_with(|| Site { name, cookies: 0, hosts: Vec::new() });
        site.cookies += n;
        site.hosts.push(host.to_string());
    }
    Ok(sites.into_values().collect())
}

/// The cookies of the sites you picked. For Chromium browsers this is when
/// macOS asks about the Keychain; it waits for your answer, so never call it
/// on the main thread.
pub fn read(profile: &Profile, sites: &[Site]) -> Result<Found, String> {
    read_with(profile, sites, keychain_key)
}

fn read_with(profile: &Profile, sites: &[Site], key: impl FnOnce(&str, &str) -> Result<Vec<u8>, String>) -> Result<Found, String> {
    let hosts: HashSet<&str> = sites.iter().flat_map(|s| s.hosts.iter().map(String::as_str)).collect();
    if hosts.is_empty() {
        return Ok(Found { cookies: Vec::new(), skipped: 0 });
    }
    let copy = Copy::of(&profile.db)?;
    let usable = copy.usable(profile.store, unix_now())?;
    // In hex, a host can't be anything but a value in the query, and what
    // comes back can't be mangled on its way through JSON.
    let list = hosts.iter().map(|h| format!("'{}'", hex(h.as_bytes()))).collect::<Vec<_>>().join(",");
    let rows = match profile.store {
        Store::Chromium { .. } => copy.query(&format!(
            "SELECT hex(host_key) AS host, hex(name) AS name, hex(value) AS value, hex(encrypted_value) AS sealed, hex(path) AS path, \
             CASE WHEN has_expires THEN expires_utc / 1000000 - {CHROMIUM_EPOCH} END AS expires, \
             is_secure AS secure, is_httponly AS http_only, samesite AS same_site \
             FROM cookies WHERE hex(host_key) IN ({list}) AND {usable};"
        ))?,
        Store::Firefox => copy.query(&format!(
            "SELECT hex(host) AS host, hex(name) AS name, hex(value) AS value, hex(path) AS path, \
             CASE WHEN expiry > {MILLIS} THEN expiry / 1000 ELSE expiry END AS expires, \
             isSecure AS secure, isHttpOnly AS http_only, sameSite AS same_site \
             FROM moz_cookies WHERE hex(host) IN ({list}) AND {usable};"
        ))?,
    };
    let sealed = rows.iter().any(|r| r["sealed"].as_str().is_some_and(|s| !s.is_empty()));
    let (key, bound) = match profile.store {
        Store::Chromium { service, account } if sealed => {
            // Since version 24, values start with a hash of their host.
            let version = copy.query("SELECT CAST(value AS INTEGER) AS v FROM meta WHERE key = 'version';")?;
            let version = version.first().and_then(|r| r["v"].as_i64()).unwrap_or(0);
            (Some(derive_key(&key(service, account)?)?), version >= 24)
        }
        _ => (None, false),
    };
    drop(copy);
    let total = rows.len();
    let cookies: Vec<Cookie> = rows
        .iter()
        .filter_map(|row| {
            let text = |k: &str| String::from_utf8(unhex(row[k].as_str()?)?).ok();
            let domain = text("host")?;
            let sealed = unhex(row["sealed"].as_str().unwrap_or_default())?;
            let value = match &key {
                Some(key) if !sealed.is_empty() => open(&sealed, key, bound.then_some(domain.as_str()))?,
                _ => text("value")?,
            };
            let flag = |k: &str| row[k].as_i64().unwrap_or(0) != 0;
            let same_site = match (profile.store, row["same_site"].as_i64()) {
                (_, Some(2)) => Some("strict"),
                (_, Some(1)) => Some("lax"),
                // Chromium treats a cookie that doesn't say as Lax.
                (Store::Chromium { .. }, Some(-1)) => Some("lax"),
                _ => None,
            };
            Some(Cookie {
                name: text("name")?,
                value,
                path: text("path").filter(|p| p.starts_with('/')).unwrap_or_else(|| "/".into()),
                domain,
                expires: row["expires"].as_i64(),
                secure: flag("secure"),
                http_only: flag("http_only"),
                same_site,
            })
        })
        .collect();
    if cookies.is_empty() && total > 0 {
        return Err(format!("Vibe couldn't unlock {}'s cookies. It may have changed how it stores them.", profile.browser));
    }
    Ok(Found { skipped: total - cookies.len(), cookies })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

// ---------- unlocking Chromium's values ----------

/// Decrypt a value. `host`: it must start with this host's hash, which
/// shows it wasn't moved here from another site's cookie.
fn open(sealed: &[u8], key: &[u8; 16], host: Option<&str>) -> Option<String> {
    let mut plain = decrypt(sealed.strip_prefix(b"v10")?, key)?;
    if let Some(host) = host {
        if !plain.starts_with(&Sha256::digest(host.as_bytes())) {
            return None;
        }
        plain.drain(..32);
    }
    String::from_utf8(plain).ok()
}

/// Ask the Keychain for a browser's key. gx asks for itself, rather than
/// through the `security` program, so macOS's question names gx, and
/// "Always Allow" wouldn't let every other script read the key too.
#[cfg(target_os = "macos")]
fn keychain_key(service: &str, account: &str) -> Result<Vec<u8>, String> {
    security_framework::passwords::get_generic_password(service, account).map_err(|e| match e.code() {
        // Cancelled, or denied.
        -128 | -25293 => "You didn't allow Vibe to use the key, so nothing was imported.".into(),
        -25300 => format!("The Keychain has no \"{service}\" key, so Vibe can't unlock these cookies."),
        code => format!("The Keychain couldn't give Vibe the \"{service}\" key (error {code})."),
    })
}

#[cfg(not(target_os = "macos"))]
fn keychain_key(_: &str, _: &str) -> Result<Vec<u8>, String> {
    Err("Importing cookies is only available on macOS so far".into())
}

/// macOS's own crypto, in libSystem.
#[cfg(target_os = "macos")]
mod crypto {
    use std::ffi::{c_char, c_void};
    unsafe extern "C" {
        pub fn CCKeyDerivationPBKDF(
            algorithm: u32, password: *const c_char, password_len: usize, salt: *const u8, salt_len: usize,
            prf: u32, rounds: u32, key: *mut u8, key_len: usize,
        ) -> i32;
        pub fn CCCrypt(
            op: u32, algorithm: u32, options: u32, key: *const c_void, key_len: usize, iv: *const c_void,
            input: *const c_void, input_len: usize, out: *mut c_void, out_size: usize, out_len: *mut usize,
        ) -> i32;
    }
}

/// Chromium's key on macOS: PBKDF2-HMAC-SHA1 of the Keychain password.
#[cfg(target_os = "macos")]
fn derive_key(password: &[u8]) -> Result<[u8; 16], String> {
    let (salt, mut key) = (b"saltysalt", [0u8; 16]);
    // kCCPBKDF2, kCCPRFHmacAlgSHA1
    let status = unsafe {
        crypto::CCKeyDerivationPBKDF(2, password.as_ptr().cast(), password.len(), salt.as_ptr(), salt.len(), 1, 1003, key.as_mut_ptr(), key.len())
    };
    if status == 0 { Ok(key) } else { Err("Couldn't make the key to unlock the cookies".into()) }
}

/// AES-128-CBC with PKCS#7 padding; `decrypt` false encrypts (for tests).
#[cfg(target_os = "macos")]
fn aes(input: &[u8], key: &[u8; 16], decrypt: bool) -> Option<Vec<u8>> {
    let iv = [b' '; 16];
    let mut out = vec![0u8; input.len() + 16];
    let mut len = 0usize;
    // kCCAlgorithmAES, kCCOptionPKCS7Padding
    let status = unsafe {
        crypto::CCCrypt(
            decrypt as u32, 0, 1, key.as_ptr().cast(), key.len(), iv.as_ptr().cast(),
            input.as_ptr().cast(), input.len(), out.as_mut_ptr().cast(), out.len(), &mut len,
        )
    };
    out.truncate(len);
    (status == 0).then_some(out)
}

#[cfg(target_os = "macos")]
fn decrypt(sealed: &[u8], key: &[u8; 16]) -> Option<Vec<u8>> {
    aes(sealed, key, true)
}

#[cfg(not(target_os = "macos"))]
fn derive_key(_: &[u8]) -> Result<[u8; 16], String> {
    Err("Importing cookies is only available on macOS so far".into())
}

#[cfg(not(target_os = "macos"))]
fn decrypt(_: &[u8], _: &[u8; 16]) -> Option<Vec<u8>> {
    None
}

// ---------- into gx's browser ----------

/// A cookie as WebKit takes it, or None if it isn't a valid one.
#[cfg(target_os = "macos")]
fn native(c: &Cookie) -> Option<objc2::rc::Retained<objc2_foundation::NSHTTPCookie>> {
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSDate, NSHTTPCookie, NSMutableDictionary, NSString};
    let s = NSString::from_str;
    let set = NSMutableDictionary::<NSString, AnyObject>::new();
    for (key, value) in [("Name", &c.name), ("Value", &c.value), ("Domain", &c.domain), ("Path", &c.path)] {
        set.insert(&*s(key), &**s(value));
    }
    if let Some(t) = c.expires {
        set.insert(&*s("Expires"), &**NSDate::dateWithTimeIntervalSince1970(t as f64));
    }
    // Any value at all turns these on, "FALSE" too, so they're only set when on.
    if c.secure {
        set.insert(&*s("Secure"), &**s("TRUE"));
    }
    if c.http_only {
        set.insert(&*s("HttpOnly"), &**s("TRUE"));
    }
    if let Some(same_site) = c.same_site {
        set.insert(&*s("SameSite"), &**s(same_site));
    }
    unsafe { NSHTTPCookie::cookieWithProperties(&set) }
}

/// Put cookies in the browser panel's store, replacing ones with the same
/// name, host and path. Call it on the main thread, which it doesn't hold
/// up: `done` gets how many were handed over once the store has them all.
#[cfg(target_os = "macos")]
pub fn store(cookies: &[Cookie], done: impl FnOnce(usize) + 'static) {
    use std::{cell::Cell, rc::Rc};
    let Some(mtm) = objc2::MainThreadMarker::new() else { return done(0) };
    let cookies: Vec<_> = cookies.iter().filter_map(native).collect();
    let total = cookies.len();
    if total == 0 {
        return done(0);
    }
    // The store the panel's web views use.
    let store = unsafe { objc2_web_kit::WKWebsiteDataStore::defaultDataStore(mtm).httpCookieStore() };
    let (left, done) = (Rc::new(Cell::new(total)), Rc::new(Cell::new(Some(done))));
    for cookie in &cookies {
        let (left, done) = (left.clone(), done.clone());
        let stored = block2::RcBlock::new(move || {
            left.set(left.get() - 1);
            if left.get() == 0 {
                if let Some(done) = done.take() {
                    done(total);
                }
            }
        });
        unsafe { store.setCookie_completionHandler(cookie, Some(&stored)) };
    }
}

#[cfg(not(target_os = "macos"))]
pub fn store(_: &[Cookie], done: impl FnOnce(usize) + 'static) {
    done(0)
}

/// Remove every site's cookies and other data from the browser panel.
#[cfg(target_os = "macos")]
pub fn clear(done: impl FnOnce() + 'static) {
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    let done = std::cell::Cell::new(Some(done));
    let cleared = block2::RcBlock::new(move || {
        if let Some(done) = done.take() {
            done();
        }
    });
    unsafe {
        let all = objc2_web_kit::WKWebsiteDataStore::allWebsiteDataTypes(mtm);
        let ever = objc2_foundation::NSDate::dateWithTimeIntervalSince1970(0.);
        objc2_web_kit::WKWebsiteDataStore::defaultDataStore(mtm).removeDataOfTypes_modifiedSince_completionHandler(&all, &ever, &cleared);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn clear(done: impl FnOnce() + 'static) {
    done()
}

/// Made-up browsers only: these never look at a real profile or the Keychain.
#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Scratch {
            let dir = std::env::temp_dir().join(format!("gx-cookie-test-{:032x}", rand::random::<u128>()));
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }

        fn db(&self, path: &str, sql: &str) -> PathBuf {
            let db = self.0.join(path);
            std::fs::create_dir_all(db.parent().unwrap()).unwrap();
            let made = Command::new("/usr/bin/sqlite3").args(["-init", "/dev/null"]).arg(&db).arg(sql).output().unwrap();
            assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
            db
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const PASSWORD: &[u8] = b"made-up password";

    fn seal(value: &str, host: Option<&str>) -> String {
        let mut plain = host.map(|h| Sha256::digest(h.as_bytes()).to_vec()).unwrap_or_default();
        plain.extend(value.as_bytes());
        let mut out = b"v10".to_vec();
        out.extend(aes(&plain, &derive_key(PASSWORD).unwrap(), false).unwrap());
        hex(&out)
    }

    fn chromium(scratch: &Scratch, version: i64, rows: &[String]) -> Profile {
        let table = "CREATE TABLE meta(key TEXT, value TEXT); CREATE TABLE cookies(host_key TEXT, top_frame_site_key TEXT, name TEXT, value TEXT, \
                     encrypted_value BLOB, path TEXT, expires_utc INTEGER, has_expires INTEGER, is_secure INTEGER, is_httponly INTEGER, samesite INTEGER);";
        let sql = format!("{table} INSERT INTO meta VALUES('version','{version}'); INSERT INTO cookies VALUES {};", rows.join(","));
        let db = scratch.db("Google/Chrome/Default/Network/Cookies", &sql);
        Profile { browser: "Chrome", name: "Test".into(), db, store: Store::Chromium { service: "s", account: "a" } }
    }

    fn later() -> i64 {
        (unix_now() + 86_400 + CHROMIUM_EPOCH) * 1_000_000
    }

    #[test]
    fn keys_match_chromiums() {
        // RFC 6070 covers PBKDF2-HMAC-SHA1; this is Chromium's use of it, as
        // Python's hashlib.pbkdf2_hmac("sha1", b"peanuts", b"saltysalt", 1003, 16) gives it.
        assert_eq!(hex(&derive_key(b"peanuts").unwrap()), "D9A09D499B4E1B7461F28E67972C6DBD");
    }

    #[test]
    fn sites_follow_registered_domains() {
        for (host, site) in [
            (".github.com", "github.com"),
            ("gist.github.com", "github.com"),
            (".www.Example.co.uk", "example.co.uk"),
            // Other people's sites on a shared domain stay apart.
            ("alice.github.io", "alice.github.io"),
            ("bob.github.io", "bob.github.io"),
            ("co.uk", "co.uk"),
            ("localhost", "localhost"),
            ("127.0.0.1", "127.0.0.1"),
            ("[::1]", "[::1]"),
        ] {
            assert_eq!(site_of(host), site, "{host}");
        }
    }

    #[test]
    fn only_the_picked_sites_are_unlocked() {
        let scratch = Scratch::new();
        let t = later();
        let p = chromium(&scratch, 24, &[
            format!("('.github.com','','session','',X'{}','/',{t},1,1,1,1)", seal("sécret;=1", Some(".github.com"))),
            format!("('gist.github.com','','here only','plain',X'','/x',0,0,0,0,-1)"),
            // Moved from another host: its hash doesn't match.
            format!("('.github.com','','moved','',X'{}','/',{t},1,1,1,0)", seal("stolen", Some(".bank.com"))),
            format!("('.github.com','','old','',X'{}','/',1,1,1,1,1)", seal("expired", Some(".github.com"))),
            format!("('.github.com','https://other.com','embedded','',X'{}','/',{t},1,1,1,0)", seal("x", Some(".github.com"))),
            format!("('.bank.com','','money','',X'{}','/',{t},1,1,1,2)", seal("no", Some(".bank.com"))),
            "('it''s.example','','q','v',X'','/',0,0,0,0,0)".into(),
        ]);
        let all = sites(&p).unwrap();
        assert_eq!(all.iter().map(|s| (s.name.as_str(), s.cookies)).collect::<Vec<_>>(), [("bank.com", 1), ("github.com", 3), ("it's.example", 1)]);

        let found = read_with(&p, &all[1..], |_, _| Ok(PASSWORD.to_vec())).unwrap();
        assert_eq!((found.cookies.len(), found.skipped), (3, 1));
        assert!(found.cookies.iter().all(|c| !c.domain.contains("bank")));
        let c = found.cookies.iter().find(|c| c.name == "session").unwrap();
        assert_eq!((c.value.as_str(), c.domain.as_str(), c.same_site), ("sécret;=1", ".github.com", Some("lax")));
        assert!(c.secure && c.http_only && c.expires.unwrap() > unix_now());
        let c = found.cookies.iter().find(|c| c.name == "here only").unwrap();
        assert_eq!((c.domain.as_str(), c.path.as_str(), c.expires, c.same_site), ("gist.github.com", "/x", None, Some("lax")));
        assert!(!c.secure && !c.http_only);
    }

    #[test]
    fn the_keychain_is_only_asked_when_needed() {
        let scratch = Scratch::new();
        let t = later();
        let p = chromium(&scratch, 20, &[
            "('plain.com','','a','1',X'','/',0,0,0,0,0)".into(),
            format!("('sealed.com','','b','',X'{}','/',{t},1,0,0,0)", seal("2", None)),
        ]);
        let all = sites(&p).unwrap();
        let never = |_: &str, _: &str| -> Result<Vec<u8>, String> { panic!("asked the Keychain") };
        assert!(read_with(&p, &[], never).unwrap().cookies.is_empty());
        assert_eq!(read_with(&p, &all[..1], never).unwrap().cookies[0].value, "1");
        // Before version 24 values have no hash.
        assert_eq!(read_with(&p, &all[1..], |_, _| Ok(PASSWORD.to_vec())).unwrap().cookies[0].value, "2");
        assert!(read_with(&p, &all[1..], |_, _| Ok(b"wrong".to_vec())).is_err());
        assert_eq!(read_with(&p, &all[1..], |_, _| Err("no".into())).err().unwrap(), "no");
    }

    #[test]
    fn firefox_cookies_in_either_unit() {
        let scratch = Scratch::new();
        let soon = unix_now() + 1000;
        let db = scratch.db("Firefox/Profiles/ab12.default-release/cookies.sqlite", &format!(
            "PRAGMA journal_mode=WAL; CREATE TABLE moz_cookies(originAttributes TEXT, name TEXT, value TEXT, host TEXT, path TEXT, expiry INTEGER, isSecure INTEGER, isHttpOnly INTEGER, sameSite INTEGER);
             INSERT INTO moz_cookies VALUES('','a','1','.a.com','/',{soon},1,0,2),('','b','2','.a.com','/',{soon}000,0,1,0),
             ('','old','3','.a.com','/',5,0,0,0),('','older','3','.a.com','/',{MILLIS}1,0,0,0),('^userContextId=2','boxed','4','.a.com','/',{soon},0,0,0);"
        ).replace(&format!("{MILLIS}1"), &format!("{}", (unix_now() - 1000) * 1000)));
        let found = profiles_in(&scratch.0);
        assert_eq!((found.len(), found[0].browser, found[0].name.as_str(), &found[0].db), (1, "Firefox", "default-release", &db));
        let all = sites(&found[0]).unwrap();
        let mut got = read_with(&found[0], &all, |_, _| panic!("asked the Keychain")).unwrap().cookies;
        got.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(got.iter().map(|c| (c.name.as_str(), c.expires, c.same_site)).collect::<Vec<_>>(), [("a", Some(soon), Some("strict")), ("b", Some(soon), None)]);
    }

    #[test]
    fn profiles_have_the_names_you_gave_them() {
        let scratch = Scratch::new();
        let p = chromium(&scratch, 24, &["('a.com','','a','1',X'','/',0,0,0,0,0)".into()]);
        std::fs::write(scratch.0.join("Google/Chrome/Local State"), r#"{"profile":{"info_cache":{"Default":{"name":"Work"}}}}"#).unwrap();
        std::fs::create_dir_all(scratch.0.join("Google/Chrome/Empty")).unwrap();
        let found = profiles_in(&scratch.0);
        assert_eq!((found.len(), found[0].name.as_str(), &found[0].db), (1, "Work", &p.db));
        assert_eq!(found[0].keychain_item(), Some("Chrome Safe Storage"));
    }

    #[test]
    fn copies_are_private_and_deleted() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new();
        let copy = Copy::of(&scratch.db("x", "CREATE TABLE t(a);")).unwrap();
        let dir = copy.dir.clone();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        drop(copy);
        assert!(!dir.exists());
        assert!(Copy::of(&scratch.0.join("missing")).is_err());
    }

    #[test]
    fn webkit_keeps_what_protects_a_cookie() {
        let c = Cookie {
            name: "n".into(), value: "v".into(), domain: "a.com".into(), path: "/p".into(),
            expires: Some(unix_now() + 1000), secure: true, http_only: true, same_site: Some("strict"),
        };
        let n = native(&c).unwrap();
        assert!(n.isSecure() && n.isHTTPOnly() && !n.isSessionOnly());
        assert_eq!((n.domain().to_string(), n.path().to_string()), ("a.com".into(), "/p".into()));
        assert_eq!(n.sameSitePolicy().unwrap().to_string(), "strict");
        let n = native(&Cookie { domain: ".a.com".into(), expires: None, secure: false, http_only: false, same_site: None, ..c.clone() }).unwrap();
        assert!(!n.isSecure() && !n.isHTTPOnly() && n.isSessionOnly());
        assert_eq!(n.domain().to_string(), ".a.com");
        // Not valid: left out rather than crashing gx.
        assert!(native(&Cookie { name: String::new(), ..c }).is_none());
    }
}
