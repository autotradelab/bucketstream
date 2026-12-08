use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    net::IpAddr,
    path::{Path, PathBuf},
    sync::RwLock,
};

use anyhow::{Context, Result};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use uuid::Uuid;

use crate::{
    config::VISITOR_KEY_FILE,
    model::{Hostname, UnixSecond},
};

const DAY_SECONDS: i64 = 86_400;

pub struct DailyKey {
    path: PathBuf,
    active: RwLock<[u8; 40]>,
}

impl DailyKey {
    pub fn load(directory: &Path, now: UnixSecond) -> Result<Self> {
        let path = directory.join(VISITOR_KEY_FILE);
        let active = match fs::read(&path) {
            Ok(bytes) => bytes
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid visitor key file"))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Self::replace(&path, day(now))?
            }
            Err(error) => return Err(error).context("read visitor key"),
        };
        let key = Self {
            path,
            active: RwLock::new(active),
        };
        key.rotate(now)?;
        Ok(key)
    }

    pub fn rotate(&self, now: UnixSecond) -> Result<()> {
        let today = day(now);
        let active_day = {
            let active = self
                .active
                .read()
                .map_err(|_| anyhow::anyhow!("visitor key lock poisoned"))?;
            key_day(&active)
        };
        if active_day < today {
            let mut active = self
                .active
                .write()
                .map_err(|_| anyhow::anyhow!("visitor key lock poisoned"))?;
            if key_day(&active) < today {
                *active = Self::replace(&self.path, today)?;
            }
        }
        Ok(())
    }

    pub fn identify(
        &self,
        now: UnixSecond,
        host: &Hostname,
        ip: IpAddr,
        agent: &[u8],
    ) -> Result<Option<Uuid>> {
        self.rotate(now)?;
        let active = self
            .active
            .read()
            .map_err(|_| anyhow::anyhow!("visitor key lock poisoned"))?;
        if key_day(&active) != day(now) {
            return Ok(None);
        }
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&active[8..]).context("initialize visitor HMAC")?;
        drop(active);
        mac.update(b"bucketstream daily visitor v1\0");
        mac.update(host.as_str().as_bytes());
        mac.update(&[0]);
        match ip.to_canonical() {
            IpAddr::V4(ip) => {
                mac.update(&[4]);
                mac.update(&ip.octets());
            }
            IpAddr::V6(ip) => {
                mac.update(&[6]);
                mac.update(&ip.octets());
            }
        }
        mac.update(agent);
        let digest = mac.finalize().into_bytes();
        let mut id = [0; 16];
        id.copy_from_slice(&digest[..16]);
        Ok(Some(Uuid::from_bytes(id)))
    }

    fn replace(path: &Path, day: i64) -> Result<[u8; 40]> {
        let mut active = [0; 40];
        active[..8].copy_from_slice(&day.to_be_bytes());
        getrandom::fill(&mut active[8..])
            .map_err(|error| anyhow::anyhow!("generate visitor key: {error}"))?;
        let temporary = path.with_extension("next");
        match fs::remove_file(&temporary) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("remove incomplete visitor key"),
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary).context("create visitor key")?;
        file.write_all(&active).context("write visitor key")?;
        file.sync_all().context("sync visitor key")?;
        drop(file);
        fs::rename(temporary, path).context("replace visitor key")?;
        #[cfg(unix)]
        File::open(
            path.parent()
                .context("visitor key has no parent directory")?,
        )?
        .sync_all()
        .context("sync visitor key directory")?;
        Ok(active)
    }
}

fn day(now: UnixSecond) -> i64 {
    now.0.div_euclid(DAY_SECONDS)
}

fn key_day(active: &[u8; 40]) -> i64 {
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&active[..8]);
    i64::from_be_bytes(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poisoned_key_returns_an_error_without_identifying_visitors() {
        let key = DailyKey {
            path: PathBuf::new(),
            active: RwLock::new([0; 40]),
        };
        let _ = std::panic::catch_unwind(|| {
            let _guard = key.active.write().unwrap();
            panic!("simulate a panic during key rotation");
        });
        let host = Hostname::try_from("example.com".to_owned()).unwrap();
        let result = key.identify(UnixSecond(0), &host, "8.8.8.8".parse().unwrap(), b"agent");
        assert_eq!(result.unwrap_err().to_string(), "visitor key lock poisoned");
    }

    #[test]
    fn survives_restart_and_scopes_ids_to_hostname_and_utc_day() {
        let directory = std::env::temp_dir().join(format!("bucketstream-key-{}", Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let today = UnixSecond(10 * DAY_SECONDS + 5);
        let tomorrow = UnixSecond(11 * DAY_SECONDS);
        let host = Hostname::try_from("example.com".to_owned()).unwrap();
        let other_host = Hostname::try_from("other.example.com".to_owned()).unwrap();
        let ip = "8.8.8.8".parse().unwrap();
        let identify =
            |key: &DailyKey, date, host, agent| key.identify(date, host, ip, agent).unwrap();
        let key = DailyKey::load(&directory, today).unwrap();
        let first = identify(&key, today, &host, b"agent-a").unwrap();
        assert_ne!(identify(&key, today, &host, b"agent-b"), Some(first));
        assert_ne!(identify(&key, today, &other_host, b"agent-a"), Some(first));
        drop(key);
        let key = DailyKey::load(&directory, today).unwrap();
        assert_eq!(identify(&key, today, &host, b"agent-a"), Some(first));
        assert_ne!(identify(&key, tomorrow, &host, b"agent-a"), Some(first));
        assert_eq!(identify(&key, today, &host, b"agent-a"), None);
        fs::remove_dir_all(directory).unwrap();
    }
}
