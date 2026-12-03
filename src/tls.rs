use std::fs;
use std::io::BufReader;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use rcgen::{
    date_time_ymd, BasicConstraints, CertificateParams, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose, SanType, SerialNumber,
};
use rustls::ServerConfig;

pub const CA_COMMON_NAME: &str = "Monolith Local CA";

fn data_root(is_service: bool) -> PathBuf {
    if is_service {
        #[cfg(windows)]
        return PathBuf::from(r"C:\ProgramData\Monolith");
        #[cfg(not(windows))]
        return PathBuf::from("/var/lib/monolith");
    } else {
        std::env::temp_dir().join("monolith-dev")
    }
}

pub fn is_no_ca_mode(is_service: bool) -> bool {
    data_root(is_service).join("no_ca").exists()
}

pub fn set_no_ca_mode(is_service: bool, enabled: bool) {
    let root = data_root(is_service);
    let _ = fs::create_dir_all(&root);
    let marker = root.join("no_ca");
    if enabled {
        let _ = fs::write(&marker, "1");
    } else {
        let _ = fs::remove_file(&marker);
    }
}

fn tls_dir(is_service: bool) -> PathBuf {
    if is_service {
        #[cfg(windows)]
        return PathBuf::from(r"C:\ProgramData\Monolith\tls");
        #[cfg(not(windows))]
        return PathBuf::from("/var/lib/monolith/tls");
    } else {
        std::env::temp_dir().join("monolith-dev-tls")
    }
}

fn lock_file_to_root(path: &Path) {
    #[cfg(windows)]
    {
        let _ = Command::new("icacls")
            .args([
                &path.to_string_lossy(),
                "/inheritance:r",
                "/grant:r",
                "NT AUTHORITY\\SYSTEM:F",
            ])
            .output();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
}

fn expand_tls_sans(sites: &[String]) -> Vec<String> {
    let mut sans = Vec::new();
    for site in sites {
        let s = site.trim().to_lowercase();
        if s.is_empty() {
            continue;
        }
        sans.push(s.clone());
        sans.push(format!("*.{}", s));
        if s == "x.com" {
            sans.push("twitter.com".to_string());
            sans.push("*.twitter.com".to_string());
            sans.push("t.co".to_string());
        }
    }
    sans.push("localhost".to_string());
    sans.sort();
    sans.dedup();
    sans
}

pub fn ensure_and_sign_leaf(is_service: bool, sites: &[String]) -> Result<(PathBuf, PathBuf), String> {
    let dir = tls_dir(is_service);
    fs::create_dir_all(&dir).map_err(|e| format!("create tls dir: {}", e))?;
    #[cfg(unix)]
    if is_service {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }

    let ca_crt_path = dir.join("ca.crt");
    let ca_key_path = dir.join("ca.key");
    let srv_crt_path = dir.join("server.crt");
    let srv_key_path = dir.join("server.key");

    // 1. Load or create Root CA with deterministic parameters so reloaded CA always matches ca.crt
    let mut ca_params = CertificateParams::default();
    let mut ca_dn = DistinguishedName::new();
    ca_dn.push(DnType::CommonName, CA_COMMON_NAME);
    ca_dn.push(DnType::OrganizationName, "Monolith");
    ca_params.distinguished_name = ca_dn;
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    ca_params.serial_number = Some(SerialNumber::from(0x4d4f_4e4f_0001u64));
    ca_params.not_before = date_time_ymd(2025, 1, 1);
    ca_params.not_after = date_time_ymd(2035, 1, 1);

    let (ca_key, ca_cert) = if ca_key_path.exists() && ca_crt_path.exists() {
        let key_pem =
            fs::read_to_string(&ca_key_path).map_err(|e| format!("read ca.key: {}", e))?;
        let kp = KeyPair::from_pem(&key_pem).map_err(|e| format!("parse ca.key: {}", e))?;
        let cert = ca_params
            .self_signed(&kp)
            .map_err(|e| format!("ca reload self_signed: {}", e))?;
        (kp, cert)
    } else {
        let kp = KeyPair::generate().map_err(|e| format!("ca keygen: {}", e))?;
        let cert = ca_params
            .self_signed(&kp)
            .map_err(|e| format!("ca self_signed: {}", e))?;

        fs::write(&ca_key_path, kp.serialize_pem()).map_err(|e| format!("write ca.key: {}", e))?;
        fs::write(&ca_crt_path, cert.pem()).map_err(|e| format!("write ca.crt: {}", e))?;
        if is_service {
            lock_file_to_root(&ca_key_path);
            remove_ca_from_os_trust_store();
            install_ca_in_os_trust_store(&ca_crt_path);
        }
        (kp, cert)
    };

    // 2. Always (re)sign leaf cert for current blocked sites list
    let sans = expand_tls_sans(sites);
    let mut srv_params = CertificateParams::default();
    let mut srv_dn = DistinguishedName::new();
    srv_dn.push(
        DnType::CommonName,
        sites
            .first()
            .cloned()
            .unwrap_or_else(|| "localhost".to_string()),
    );
    srv_dn.push(DnType::OrganizationName, "Monolith");
    srv_params.distinguished_name = srv_dn;
    srv_params.is_ca = IsCa::NoCa;
    srv_params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    srv_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];

    for name in sans {
        if let Ok(ia5) = name.try_into() {
            srv_params.subject_alt_names.push(SanType::DnsName(ia5));
        }
    }
    srv_params
        .subject_alt_names
        .push(SanType::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST)));
    srv_params
        .subject_alt_names
        .push(SanType::IpAddress(IpAddr::V6(Ipv6Addr::LOCALHOST)));

    let srv_key = KeyPair::generate().map_err(|e| format!("srv keygen: {}", e))?;
    let srv_cert = srv_params
        .signed_by(&srv_key, &ca_cert, &ca_key)
        .map_err(|e| format!("srv signed_by: {}", e))?;

    fs::write(&srv_crt_path, srv_cert.pem()).map_err(|e| format!("write server.crt: {}", e))?;
    fs::write(&srv_key_path, srv_key.serialize_pem())
        .map_err(|e| format!("write server.key: {}", e))?;
    if is_service {
        lock_file_to_root(&srv_key_path);
    }

    Ok((srv_crt_path, srv_key_path))
}

#[cfg(windows)]
pub fn install_ca_in_os_trust_store(ca_crt_path: &Path) {
    let _ = Command::new("certutil")
        .args(["-addstore", "-f", "Root", &ca_crt_path.to_string_lossy()])
        .output();

    let _ = Command::new("reg")
        .args([
            "add",
            r"HKLM\SOFTWARE\Policies\Mozilla\Firefox\Certificates",
            "/v",
            "ImportEnterpriseRoots",
            "/t",
            "REG_DWORD",
            "/d",
            "1",
            "/f",
        ])
        .output();
}

#[cfg(target_os = "macos")]
pub fn install_ca_in_os_trust_store(ca_crt_path: &Path) {
    let _ = Command::new("security")
        .args([
            "add-trusted-cert",
            "-d",
            "-r",
            "trustRoot",
            "-k",
            "/Library/Keychains/System.keychain",
            &ca_crt_path.to_string_lossy(),
        ])
        .output();
}

#[cfg(target_os = "linux")]
pub fn install_ca_in_os_trust_store(ca_crt_path: &Path) {
    // Debian / Ubuntu
    let deb_dir = Path::new("/usr/local/share/ca-certificates");
    if deb_dir.exists() {
        let _ = fs::copy(ca_crt_path, deb_dir.join("monolith-ca.crt"));
        let _ = Command::new("update-ca-certificates").output();
    }
    // Fedora / RHEL / Arch
    let rpm_dir = Path::new("/etc/pki/ca-trust/source/anchors");
    if rpm_dir.exists() {
        let _ = fs::copy(ca_crt_path, rpm_dir.join("monolith-ca.crt"));
        let _ = Command::new("update-ca-trust").args(["extract"]).output();
    }
    // Chrome / Chromium NSS DB for each user in /home
    if let Ok(entries) = fs::read_dir("/home") {
        for entry in entries.flatten() {
            let nssdb = entry.path().join(".pki/nssdb");
            if nssdb.exists() {
                let _ = Command::new("certutil")
                    .args([
                        "-d",
                        &format!("sql:{}", nssdb.to_string_lossy()),
                        "-A",
                        "-t",
                        "C,,",
                        "-n",
                        CA_COMMON_NAME,
                        "-i",
                        &ca_crt_path.to_string_lossy(),
                    ])
                    .output();
            }
        }
    }
}

#[cfg(windows)]
fn remove_ca_from_os_trust_store() {
    let _ = Command::new("certutil")
        .args(["-delstore", "Root", CA_COMMON_NAME])
        .output();
}

#[cfg(target_os = "macos")]
fn remove_ca_from_os_trust_store() {
    let _ = Command::new("security")
        .args([
            "delete-certificate",
            "-c",
            CA_COMMON_NAME,
            "/Library/Keychains/System.keychain",
        ])
        .output();
}

#[cfg(target_os = "linux")]
fn remove_ca_from_os_trust_store() {
    let _ = fs::remove_file("/usr/local/share/ca-certificates/monolith-ca.crt");
    let _ = Command::new("update-ca-certificates").args(["--fresh"]).output();
    let _ = fs::remove_file("/etc/pki/ca-trust/source/anchors/monolith-ca.crt");
    let _ = Command::new("update-ca-trust").args(["extract"]).output();
    if let Ok(entries) = fs::read_dir("/home") {
        for entry in entries.flatten() {
            let nssdb = entry.path().join(".pki/nssdb");
            if nssdb.exists() {
                let _ = Command::new("certutil")
                    .args([
                        "-d",
                        &format!("sql:{}", nssdb.to_string_lossy()),
                        "-D",
                        "-n",
                        CA_COMMON_NAME,
                    ])
                    .output();
            }
        }
    }
}

pub fn remove_local_ca() {
    remove_ca_from_os_trust_store();
    #[cfg(windows)]
    {
        let _ = fs::remove_dir_all(r"C:\ProgramData\Monolith\tls");
        let _ = fs::remove_file(r"C:\ProgramData\Monolith\no_ca");
    }
    #[cfg(not(windows))]
    {
        let _ = fs::remove_dir_all("/var/lib/monolith/tls");
        let _ = fs::remove_file("/var/lib/monolith/no_ca");
    }
}

pub fn load_rustls_config(is_service: bool, sites: &[String]) -> Result<Arc<ServerConfig>, String> {
    let (crt_path, key_path) = ensure_and_sign_leaf(is_service, sites)?;

    let crt_file = fs::File::open(&crt_path).map_err(|e| format!("open server.crt: {}", e))?;
    let mut crt_reader = BufReader::new(crt_file);
    let certs: Vec<_> = rustls_pemfile::certs(&mut crt_reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("parse server.crt: {}", e))?;

    let key_file = fs::File::open(&key_path).map_err(|e| format!("open server.key: {}", e))?;
    let mut key_reader = BufReader::new(key_file);
    let key = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|e| format!("parse server.key: {}", e))?
        .ok_or_else(|| "no private key in server.key".to_string())?;

    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("rustls ServerConfig: {}", e))?;

    Ok(Arc::new(config))
}
