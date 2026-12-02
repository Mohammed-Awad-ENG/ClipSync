use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use clipsync_proto::{derive_device_id, device_pk_from_seed, MasterKey};
use directories::{BaseDirs, ProjectDirs};
use rand::RngCore;
use rcgen::generate_simple_self_signed;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedDevice {
    pub device_id: String,
    pub device_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinuxConfig {
    pub relay_url: String,
    pub device_id: String,
    pub device_name: String,
    pub lan_port: u16,
    pub sync_enabled: bool,
    pub image_max_dim: u32,
    pub webp_quality: f32,
    #[serde(default = "default_true")]
    pub run_in_background: bool,
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default = "default_true")]
    pub notifications_enabled: bool,
    #[serde(default = "default_true")]
    pub send_text_enabled: bool,
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default)]
    pub paired_device_name: Option<String>,
    #[serde(default)]
    pub known_devices: Vec<SavedDevice>,
    #[serde(default)]
    pub revoked_devices: Vec<String>,
    #[serde(default)]
    pub recent_msg_ids: Vec<String>,
    #[serde(default)]
    pub last_seq_by_device: HashMap<String, (u64, u64)>,
    #[serde(default, rename = "device_sk_hex", skip_serializing)]
    pub legacy_device_sk_hex: Option<String>,
}

impl Default for LinuxConfig {
    fn default() -> Self {
        let mut sk_seed = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut sk_seed);
        let pk = device_pk_from_seed(&sk_seed);
        let id = derive_device_id(&pk);
        let host = hostname::get()
            .ok()
            .and_then(|s| s.into_string().ok())
            .unwrap_or_else(|| "linux-desktop".into());

        Self {
            relay_url: String::new(),
            device_id: hex::encode(id),
            device_name: host,
            lan_port: 8765,
            sync_enabled: true,
            image_max_dim: 1920,
            webp_quality: 80.0,
            run_in_background: true,
            auto_start: false,
            notifications_enabled: true,
            send_text_enabled: true,
            theme: ThemeMode::System,
            paired_device_name: None,
            known_devices: Vec::new(),
            revoked_devices: Vec::new(),
            recent_msg_ids: Vec::new(),
            last_seq_by_device: HashMap::new(),
            legacy_device_sk_hex: None,
        }
    }
}

#[derive(Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub key_file: PathBuf,
    pub device_key_file: PathBuf,
    pub cert_file: PathBuf,
    pub key_pem_file: PathBuf,
    pub socket_file: PathBuf,
}

impl AppPaths {
    pub fn discover() -> Result<Self> {
        let proj = ProjectDirs::from("io", "clipsync", "clipsync")
            .context("unable to determine XDG config directory")?;
        let config_dir = proj.config_dir().to_path_buf();
        let runtime_dir = proj
            .runtime_dir()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| config_dir.clone());

        Ok(Self {
            config_file: config_dir.join("config.toml"),
            key_file: config_dir.join("master.key"),
            device_key_file: config_dir.join("device.key"),
            cert_file: config_dir.join("lan_cert.pem"),
            key_pem_file: config_dir.join("lan_key.pem"),
            socket_file: runtime_dir.join("clipsync.sock"),
            config_dir,
        })
    }

    pub fn from_dir(dir: &Path) -> Self {
        Self {
            config_dir: dir.to_path_buf(),
            config_file: dir.join("config.toml"),
            key_file: dir.join("master.key"),
            device_key_file: dir.join("device.key"),
            cert_file: dir.join("lan_cert.pem"),
            key_pem_file: dir.join("lan_key.pem"),
            socket_file: dir.join("clipsync.sock"),
        }
    }
}

impl LinuxConfig {
    pub fn load_or_create(paths: &AppPaths) -> Result<Self> {
        ensure_private_dir(&paths.config_dir)?;
        if paths.config_file.exists() {
            let raw = fs::read_to_string(&paths.config_file)?;
            let mut cfg: Self = toml::from_str(&raw)?;
            migrate_legacy_device_key(paths, &mut cfg)?;
            Ok(cfg)
        } else {
            let cfg = Self::default();
            cfg.save(paths)?;
            Ok(cfg)
        }
    }

    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        ensure_private_dir(&paths.config_dir)?;
        let raw = toml::to_string_pretty(self)?;
        fs::write(&paths.config_file, raw)?;
        Ok(())
    }

    pub fn device_id_bytes(&self) -> Result<[u8; 16]> {
        let bytes = hex::decode(&self.device_id)?;
        bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("device_id must be 16 bytes hex"))
    }
}

pub fn load_or_create_device_key(paths: &AppPaths, cfg: &mut LinuxConfig) -> Result<[u8; 32]> {
    ensure_private_dir(&paths.config_dir)?;
    migrate_legacy_device_key(paths, cfg)?;
    if paths.device_key_file.exists() {
        let raw = fs::read_to_string(&paths.device_key_file)?;
        let bytes = hex::decode(raw.trim())?;
        let seed: [u8; 32] = bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("device.key must be 32 bytes hex"))?;
        let expected_id = hex::encode(derive_device_id(&device_pk_from_seed(&seed)));
        if cfg.device_id != expected_id {
            cfg.device_id = expected_id;
            cfg.save(paths)?;
        }
        return Ok(seed);
    }
    let mut seed = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut seed);
    write_secret_file(&paths.device_key_file, hex::encode(seed).as_bytes())?;
    cfg.device_id = hex::encode(derive_device_id(&device_pk_from_seed(&seed)));
    cfg.save(paths)?;
    Ok(seed)
}

fn ensure_private_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn apply_autostart(enabled: bool) -> Result<()> {
    let base = BaseDirs::new().context("unable to determine XDG base directories")?;
    let autostart_dir = base.config_dir().join("autostart");
    let desktop_path = autostart_dir.join("clipsync.desktop");

    if enabled {
        fs::create_dir_all(&autostart_dir)?;
        let exe = std::env::current_exe()
            .ok()
            .and_then(|p| p.into_os_string().into_string().ok())
            .unwrap_or_else(|| "clipsync".into());
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=ClipSync\nComment=Fast encrypted clipboard sync\nExec={exe} gui --minimized\nIcon=clipsync\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
        );
        fs::write(desktop_path, content)?;
    } else if desktop_path.exists() {
        fs::remove_file(desktop_path)?;
    }
    Ok(())
}

pub fn load_or_create_master_key(paths: &AppPaths) -> Result<MasterKey> {
    fs::create_dir_all(&paths.config_dir)?;
    if paths.key_file.exists() {
        let raw = fs::read_to_string(&paths.key_file)?;
        let bytes = hex::decode(raw.trim())?;
        Ok(MasterKey::from_slice(&bytes)?)
    } else {
        let mk = MasterKey::generate();
        save_master_key(paths, &mk)?;
        Ok(mk)
    }
}

pub fn save_master_key(paths: &AppPaths, mk: &MasterKey) -> Result<()> {
    fs::create_dir_all(&paths.config_dir)?;
    write_secret_file(&paths.key_file, hex::encode(mk.0).as_bytes())
}

pub struct LanTlsIdentity {
    pub cert_pem: String,
    pub key_pem: String,
    pub cert_sha256: String,
}

pub fn load_or_create_lan_tls(paths: &AppPaths, device_name: &str) -> Result<LanTlsIdentity> {
    fs::create_dir_all(&paths.config_dir)?;
    if paths.cert_file.exists() && paths.key_pem_file.exists() {
        let cert_pem = fs::read_to_string(&paths.cert_file)?;
        let key_pem = fs::read_to_string(&paths.key_pem_file)?;
        let der = rustls_pemfile::certs(&mut cert_pem.as_bytes())
            .next()
            .context("empty cert pem")??;
        let cert_sha256 = hex::encode(Sha256::digest(der.as_ref()));
        return Ok(LanTlsIdentity {
            cert_pem,
            key_pem,
            cert_sha256,
        });
    }

    let subject_alt_names = vec![
        "localhost".to_string(),
        "clipsync.local".to_string(),
        format!("{device_name}.local"),
    ];
    let cert = generate_simple_self_signed(subject_alt_names)?;
    let cert_pem = cert.cert.pem();
    let key_pem = cert.key_pair.serialize_pem();
    let cert_sha256 = hex::encode(Sha256::digest(cert.cert.der().as_ref()));

    write_secret_file(&paths.cert_file, cert_pem.as_bytes())?;
    write_secret_file(&paths.key_pem_file, key_pem.as_bytes())?;

    Ok(LanTlsIdentity {
        cert_pem,
        key_pem,
        cert_sha256,
    })
}

fn migrate_legacy_device_key(paths: &AppPaths, cfg: &mut LinuxConfig) -> Result<()> {
    let Some(raw_hex) = cfg.legacy_device_sk_hex.take() else {
        return Ok(());
    };
    let trimmed = raw_hex.trim();
    if !paths.device_key_file.exists() && !trimmed.is_empty() {
        let bytes = hex::decode(trimmed).context("invalid legacy device_sk_hex")?;
        let seed: [u8; 32] = bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("legacy device_sk_hex must be 32 bytes hex"))?;
        write_secret_file(&paths.device_key_file, trimmed.as_bytes())?;
        cfg.device_id = hex::encode(derive_device_id(&device_pk_from_seed(&seed)));
    }
    cfg.save(paths)?;
    Ok(())
}

fn write_secret_file(path: &Path, content: &[u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(content)?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, content)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_migrate_legacy_device_sk_hex() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::from_dir(dir.path());
        let key_hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let base_toml = toml::to_string_pretty(&LinuxConfig::default()).unwrap();
        fs::write(
            &paths.config_file,
            format!("device_sk_hex = \"{key_hex}\"\n{base_toml}"),
        )
        .unwrap();

        let cfg = LinuxConfig::load_or_create(&paths).unwrap();
        assert!(paths.device_key_file.exists());
        assert_eq!(fs::read_to_string(&paths.device_key_file).unwrap(), key_hex);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&paths.device_key_file)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let updated_toml = fs::read_to_string(&paths.config_file).unwrap();
        assert!(!updated_toml.contains("device_sk_hex"));
        assert!(!cfg.device_id.is_empty());
    }

    #[test]
    fn test_migrate_keeps_existing_device_key() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::from_dir(dir.path());
        let existing_hex = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let old_hex = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        fs::write(&paths.device_key_file, existing_hex).unwrap();
        let base_toml = toml::to_string_pretty(&LinuxConfig::default()).unwrap();
        fs::write(
            &paths.config_file,
            format!("device_sk_hex = \"{old_hex}\"\n{base_toml}"),
        )
        .unwrap();

        let _cfg = LinuxConfig::load_or_create(&paths).unwrap();
        assert_eq!(
            fs::read_to_string(&paths.device_key_file).unwrap(),
            existing_hex
        );
        let updated_toml = fs::read_to_string(&paths.config_file).unwrap();
        assert!(!updated_toml.contains("device_sk_hex"));
    }

    #[test]
    fn test_default_relay_url_empty() {
        let cfg = LinuxConfig::default();
        assert!(cfg.relay_url.is_empty());
    }
}
