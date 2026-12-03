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

fn tls_dir(is_service: bool) -> PathBuf {
    if is_service {
        PathBuf::from(r"C:\ProgramData\Monolith\tls")
    } else {
        std::env::temp_dir().join("monolith-dev-tls")
    }
}

fn lock_file_to_system(path: &Path) {
    let _ = Command::new("icacls")
        .args([
            &path.to_string_lossy(),
            "/inheritance:r",
            "/grant:r",
            "NT AUTHORITY\\SYSTEM:F",
        ])
        .output();
}

/// Expand root domains (e.g. "instagram.com", "x.com", "reddit.com") into TLS SANs
/// (both apex and wildcard *.domain, plus twitter.com / t.co when x.com is blocked).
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

/// Ensure the local Root CA exists (trusted in Windows LocalMachine\Root + Firefox policy)
/// and (re)issue the leaf TLS certificate covering all currently blocked domains.
/// The CA private key is locked to NT AUTHORITY\SYSTEM:F so only the hardened service can sign new site SANs.
pub fn ensure_and_sign_leaf(is_service: bool, sites: &[String]) -> Result<(PathBuf, PathBuf), String> {
    let dir = tls_dir(is_service);
    fs::create_dir_all(&dir).map_err(|e| format!("create tls dir: {}", e))?;

    let ca_crt_path = dir.join("ca.crt");
    let ca_key_path = dir.join("ca.key");
    let srv_crt_path = dir.join("server.crt");
    let srv_key_path = dir.join("server.key");

    // 1. Load or create Root CA with deterministic parameters so reloaded CA always matches ca.crt in LocalMachine\Root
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
            lock_file_to_system(&ca_key_path);
            let _ = Command::new("certutil")
                .args(["-delstore", "Root", CA_COMMON_NAME])
                .output();
            install_ca_in_windows_trust_store(&ca_crt_path);
        }
        (kp, cert)
    };

    // 2. Always (re)sign leaf cert for current blocked sites list
    let sans = expand_tls_sans(sites);
    let mut srv_params = CertificateParams::default();
    let mut srv_dn = DistinguishedName::new();
    srv_dn.push(
        DnType::CommonName,
        sites.first().cloned().unwrap_or_else(|| "localhost".to_string()),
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
        lock_file_to_system(&srv_key_path);
    }

    Ok((srv_crt_path, srv_key_path))
}

pub fn install_ca_in_windows_trust_store(ca_crt_path: &Path) {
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

pub fn remove_local_ca() {
    let _ = Command::new("certutil")
        .args(["-delstore", "Root", CA_COMMON_NAME])
        .output();
    let _ = fs::remove_dir_all(r"C:\ProgramData\Monolith\tls");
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
