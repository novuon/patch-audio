//! Who may use the remote server: one login, given with a code that this
//! computer shows, and the tokens that come of it.
//!
//! The files hold hashes only, never a code or a token. They are read at
//! every request, so `omarchy-patch mcp remote forget` works at once.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const CODE_SECONDS: u64 = 10 * 60;
/// Wrong tries before a code is worth nothing. It has 49 bits.
const TRIES: u64 = 10;
pub const ACCESS_SECONDS: u64 = 60 * 60;
/// A login not used for this long is over.
const IDLE_SECONDS: u64 = 60 * 24 * 60 * 60;
/// The refresh token before the last still works this long: an answer may
/// have been lost on the way.
const GRACE_SECONDS: u64 = 60;
const LOGINS: usize = 4;
/// No 0, 1, I, L or O.
const LETTERS: &[u8; 31] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";

pub struct Tokens {
    pub access: String,
    pub refresh: String,
}

pub struct Store(PathBuf);

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn random<const N: usize>() -> std::io::Result<[u8; N]> {
    let mut b = [0; N];
    fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn hash(s: &str) -> String {
    hex(&Sha256::digest(s))
}

pub fn token() -> std::io::Result<String> {
    Ok(hex(&random::<32>()?))
}

/// PKCE's S256: base64url of the hash, without padding.
pub fn challenge(verifier: &str) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let digest = Sha256::digest(verifier);
    let mut out = String::new();
    for c in digest.chunks(3) {
        let n = c.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - c.len()));
        out.extend((0..=c.len()).map(|i| char::from(ABC[(n >> (18 - 6 * i) & 63) as usize])));
    }
    out
}

/// As typed: without its dash, in any case.
fn plain(code: &str) -> String {
    code.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_uppercase()
}

impl Store {
    pub fn open() -> std::io::Result<Store> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))
            .ok_or_else(|| std::io::Error::other("no home folder"))?;
        Store::at(&config.join("omarchy-patch/mcp-remote"))
    }

    fn at(dir: &Path) -> std::io::Result<Store> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        Ok(Store(dir.into()))
    }

    /// Held for one look or change: the command line and the server share the
    /// files.
    fn lock(&self) -> std::io::Result<fs::File> {
        let f = fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(self.0.join("lock"))?;
        f.lock()?;
        Ok(f)
    }

    fn load(&self, name: &str) -> Value {
        fs::read(self.0.join(name)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn save(&self, name: &str, v: &Value) -> std::io::Result<()> {
        let new = self.0.join(format!("{name}.new"));
        let mut f = fs::OpenOptions::new().create(true).truncate(true).write(true).mode(0o600).open(&new)?;
        f.write_all(v.to_string().as_bytes())?;
        f.sync_all()?;
        fs::rename(new, self.0.join(name))
    }

    fn drop_file(&self, name: &str) -> std::io::Result<()> {
        match fs::remove_file(self.0.join(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// A new code to log in with, once; it replaces the one before.
    pub fn code(&self) -> std::io::Result<String> {
        let mut code = String::new();
        while code.len() < 10 {
            // Below 248 = 8 × 31, so every letter is as likely.
            code.extend(random::<16>()?.iter().filter(|b| **b < 248).map(|b| char::from(LETTERS[usize::from(b % 31)])));
        }
        code.truncate(10);
        let _lock = self.lock()?;
        self.save("code.json", &json!({"hash": hash(&code), "until": now() + CODE_SECONDS, "tries": 0}))?;
        Ok(format!("{}-{}", &code[..5], &code[5..]))
    }

    /// Whether `typed` is the code; right or out of tries, it is used up.
    pub fn try_code(&self, typed: &str) -> std::io::Result<bool> {
        let _lock = self.lock()?;
        let mut code = self.load("code.json");
        let tries = code["tries"].as_u64().unwrap_or(TRIES);
        if code["until"].as_u64().unwrap_or(0) <= now() || tries >= TRIES {
            self.drop_file("code.json")?;
            return Ok(false);
        }
        let right = code["hash"] == hash(&plain(typed)).as_str();
        if right {
            self.drop_file("code.json")?;
        } else {
            code["tries"] = json!(tries + 1);
            self.save("code.json", &code)?;
        }
        Ok(right)
    }

    fn logins(&self) -> Vec<Value> {
        let mut all = self.load("logins.json").as_array().cloned().unwrap_or_default();
        all.retain(|l| l["used"].as_u64().unwrap_or(0) + IDLE_SECONDS > now());
        all
    }

    fn grant(&self, all: &mut Vec<Value>, at: Option<usize>) -> std::io::Result<Tokens> {
        let t = Tokens { access: token()?, refresh: token()? };
        let old = at.map(|i| all.remove(i)).unwrap_or_default();
        let mut access = old["access"].as_array().cloned().unwrap_or_default();
        access.retain(|a| a["until"].as_u64().unwrap_or(0) > now());
        access.insert(0, json!({"hash": hash(&t.access), "until": now() + ACCESS_SECONDS}));
        access.truncate(4);
        all.insert(0, json!({"refresh": hash(&t.refresh), "previous": old["refresh"], "rotated": now(), "used": now(), "access": access}));
        // The login unused for longest makes room.
        all.truncate(LOGINS);
        self.save("logins.json", &json!(all))?;
        Ok(t)
    }

    pub fn login(&self) -> std::io::Result<Tokens> {
        let _lock = self.lock()?;
        self.grant(&mut self.logins(), None)
    }

    /// New tokens for `refresh`, or `None`: log in again.
    pub fn refresh(&self, refresh: &str) -> std::io::Result<Option<Tokens>> {
        let _lock = self.lock()?;
        let (mut all, h) = (self.logins(), hash(refresh));
        let late = |l: &Value| l["previous"] == h.as_str() && l["rotated"].as_u64().unwrap_or(0) + GRACE_SECONDS > now();
        match all.iter().position(|l| l["refresh"] == h.as_str() || late(l)) {
            Some(i) => self.grant(&mut all, Some(i)).map(Some),
            None => Ok(None),
        }
    }

    pub fn allows(&self, access: &str) -> bool {
        let Ok(_lock) = self.lock() else { return false };
        let h = hash(access);
        self.logins()
            .iter()
            .flat_map(|l| l["access"].as_array().into_iter().flatten())
            .any(|a| a["hash"] == h.as_str() && a["until"].as_u64().unwrap_or(0) > now())
    }

    /// Everyone out, and no code to come in with.
    pub fn forget(&self) -> std::io::Result<()> {
        let _lock = self.lock()?;
        self.drop_file("code.json")?;
        self.drop_file("logins.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("patch-mcp-login-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Store::at(&dir).unwrap()
    }

    #[test]
    fn a_code_works_once_and_not_after_ten_wrong_ones() {
        let s = store("code");
        assert!(!s.try_code("").unwrap(), "no code: no login");
        let code = s.code().unwrap();
        assert!(!s.try_code("AAAAA-AAAAA").unwrap());
        assert!(s.try_code(&format!(" {} ", code.to_lowercase())).unwrap());
        assert!(!s.try_code(&code).unwrap());
        let code = s.code().unwrap();
        for _ in 0..TRIES {
            assert!(!s.try_code("nope").unwrap());
        }
        assert!(!s.try_code(&code).unwrap());
        // Too late.
        let code = s.code().unwrap();
        let mut file = s.load("code.json");
        file["until"] = json!(now());
        s.save("code.json", &file).unwrap();
        assert!(!s.try_code(&code).unwrap());
        fs::remove_dir_all(&s.0).unwrap();
    }

    #[test]
    fn tokens_turn_over_expire_and_are_forgotten() {
        let s = store("tokens");
        let a = s.login().unwrap();
        assert!(s.allows(&a.access) && !s.allows(&a.refresh) && !s.allows(""));
        let on_disk = fs::read_to_string(s.0.join("logins.json")).unwrap();
        assert!(!on_disk.contains(&a.access) && !on_disk.contains(&a.refresh));
        let b = s.refresh(&a.refresh).unwrap().unwrap();
        assert!(s.allows(&a.access) && s.allows(&b.access));
        assert!(s.refresh(&b.access).unwrap().is_none());
        // The answer got lost: the old one works, for a moment.
        let c = s.refresh(&a.refresh).unwrap().unwrap();
        assert!(s.refresh(&a.refresh).unwrap().is_none(), "two turns ago is over");
        let mut all = s.logins();
        all[0]["access"][0]["until"] = json!(now());
        all[0]["rotated"] = json!(now() - GRACE_SECONDS);
        s.save("logins.json", &json!(all)).unwrap();
        assert!(!s.allows(&c.access));
        assert!(s.refresh(&b.refresh).unwrap().is_none());
        assert!(s.refresh(&c.refresh).unwrap().is_some());
        all[0]["used"] = json!(now() - IDLE_SECONDS);
        s.save("logins.json", &json!(all)).unwrap();
        assert!(s.refresh(&c.refresh).unwrap().is_none(), "unused for too long");
        let d = s.login().unwrap();
        s.forget().unwrap();
        assert!(!s.allows(&d.access) && s.refresh(&d.refresh).unwrap().is_none());
        fs::remove_dir_all(&s.0).unwrap();
    }

    #[test]
    fn the_challenge_is_the_standard_s() {
        // RFC 7636, appendix B.
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }
}
