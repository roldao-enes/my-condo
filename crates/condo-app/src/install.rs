//! Downloading and installing a newer version (best effort).
//!
//! Only ever fed an [`Asset`] taken from a manifest whose signature was verified (see
//! `updates`), so the SHA-256 and size it carries are trustworthy: the download is accepted only
//! if both match. Installing then depends on what the release file is, using nothing but tools
//! every machine of that kind already has:
//!
//! * `.exe` (Windows, one file): the running executable is renamed aside and the new one put in
//!   its place (Windows allows renaming a running file, not overwriting it).
//! * `.dmg` (macOS): mounted with `hdiutil`, the app bundle copied over the running one with `ditto`.
//! * `.deb` (Linux): `apt-get install` through `pkexec` (the desktop's own password prompt).
//!
//! Whenever that is not possible (no permission, a tool missing, a development build that is not
//! installed anywhere) the verified file is handed to the system, which opens its own installer,
//! so the person is never worse off than with the old "Ver novidades" link.
//! The new version runs after the app is restarted; nothing is restarted here.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use condo_update::Asset;
use sha2::{Digest, Sha256};

/// No release file is anywhere near this; anything larger is not ours.
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("Esta atualização não traz um ficheiro para este sistema.")]
    NoAsset,
    #[error("Não foi possível transferir a atualização: {0}")]
    Download(String),
    #[error("O ficheiro transferido não corresponde ao publicado e foi ignorado.")]
    Corrupt,
    #[error("Não foi possível instalar a atualização: {0}")]
    Install(String),
}

/// How an installation ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed {
    /// The new version is in place and runs the next time the app starts.
    Replaced,
    /// Downloaded and verified, but left to the system's installer, now open.
    HandedOff(PathBuf),
}

/// Behind a trait so UI tests need neither a network nor a real installation.
pub trait UpdateInstaller: Send + Sync {
    fn install(&self, version: &str, asset: &Asset) -> Result<Installed, InstallError>;
}

/// The real thing. Files are kept under `work_dir/<version>/`, a new empty folder per attempt.
pub struct SystemInstaller {
    work_dir: PathBuf,
    https_only: bool,
}

impl SystemInstaller {
    pub fn new(work_dir: PathBuf) -> Self {
        Self {
            work_dir,
            https_only: true,
        }
    }
}

impl UpdateInstaller for SystemInstaller {
    fn install(&self, version: &str, asset: &Asset) -> Result<Installed, InstallError> {
        // A manifest is trusted, but a file name that climbs out of the folder never is.
        let name = Path::new(&asset.name).file_name().map(PathBuf::from);
        let safe = version.chars().all(|c| c.is_ascii_digit() || c == '.');
        let (Some(name), true) = (name, safe) else {
            return Err(InstallError::Corrupt);
        };
        if name.as_os_str() != asset.name.as_str() {
            return Err(InstallError::Corrupt);
        }
        let dir = self.work_dir.join(version);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|e| InstallError::Download(e.to_string()))?;
        let file = dir.join(name);
        download(asset, &file, self.https_only)?;

        match install_file(&file, &dir) {
            Ok(()) => {
                let _ = fs::remove_dir_all(&dir);
                Ok(Installed::Replaced)
            }
            Err(why) => match open::that_detached(&file) {
                Ok(()) => Ok(Installed::HandedOff(file)),
                Err(_) => Err(InstallError::Install(why)),
            },
        }
    }
}

/// Streams the file to `target`, refusing anything of another size or hash than published.
pub fn download(asset: &Asset, target: &Path, https_only: bool) -> Result<(), InstallError> {
    let fail = |e: &dyn std::fmt::Display| InstallError::Download(e.to_string());
    if asset.size == 0 || asset.size > MAX_DOWNLOAD_BYTES {
        return Err(InstallError::Corrupt);
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(https_only)
        .timeout_global(Some(Duration::from_secs(15 * 60)))
        .user_agent("meu-condominio-update")
        .build()
        .into();
    let mut response = agent.get(&asset.url).call().map_err(|e| fail(&e))?;
    let mut reader = response.body_mut().as_reader().take(asset.size + 1);
    let mut out = File::create(target).map_err(|e| fail(&e))?;
    let (mut hash, mut total) = (Sha256::new(), 0u64);
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buffer).map_err(|e| fail(&e))?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        out.write_all(&buffer[..n]).map_err(|e| fail(&e))?;
        total += n as u64;
    }
    out.sync_all().map_err(|e| fail(&e))?;
    drop(out);
    let digest: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if total != asset.size || !digest.eq_ignore_ascii_case(&asset.sha256) {
        let _ = fs::remove_file(target);
        return Err(InstallError::Corrupt);
    }
    Ok(())
}

fn install_file(file: &Path, work: &Path) -> Result<(), String> {
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".exe") {
        replace_executable(file)
    } else if lower.ends_with(".dmg") {
        install_dmg(file, work)
    } else if lower.ends_with(".deb") {
        install_deb(file)
    } else {
        Err(format!("tipo de ficheiro desconhecido: {name}"))
    }
}

fn run(command: &mut Command) -> Result<(), String> {
    let output = command.output().map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

/// Windows: the single-file app. Rename the running file aside, copy the new one in, undo on error.
fn replace_executable(new: &Path) -> Result<(), String> {
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    swap_file(new, &current)
}

fn swap_file(new: &Path, current: &Path) -> Result<(), String> {
    let old = current.with_extension("old");
    let _ = fs::remove_file(&old); // left over from the previous update
    fs::rename(current, &old).map_err(|e| e.to_string())?;
    if let Err(e) = fs::copy(new, current) {
        let _ = fs::remove_file(current);
        let _ = fs::rename(&old, current);
        return Err(e.to_string());
    }
    let _ = fs::remove_file(&old); // fails while it is running on Windows: removed next time
    Ok(())
}

/// macOS: mount the disk image, copy the app over the running bundle, unmount.
fn install_dmg(dmg: &Path, work: &Path) -> Result<(), String> {
    let bundle = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
        .ok_or("a aplicação não está instalada como pacote .app")?;
    let mount = work.join("mount");
    fs::create_dir_all(&mount).map_err(|e| e.to_string())?;
    run(Command::new("hdiutil")
        .args([
            "attach",
            "-nobrowse",
            "-readonly",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(&mount)
        .arg(dmg))?;
    let result = (|| {
        let source = fs::read_dir(&mount)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "app"))
            .ok_or("o disco de instalação não contém a aplicação")?;
        let parent = bundle.parent().ok_or("sem pasta de instalação")?;
        let staged = parent.join(".meu-condominio-new.app");
        let old = parent.join(".meu-condominio-old.app");
        let _ = fs::remove_dir_all(&staged);
        let _ = fs::remove_dir_all(&old);
        run(Command::new("ditto").arg(&source).arg(&staged))?;
        fs::rename(&bundle, &old).map_err(|e| e.to_string())?;
        if let Err(e) = fs::rename(&staged, &bundle) {
            let _ = fs::rename(&old, &bundle);
            return Err(e.to_string());
        }
        let _ = fs::remove_dir_all(&old);
        Ok(())
    })();
    let _ = run(Command::new("hdiutil")
        .arg("detach")
        .arg(&mount)
        .arg("-force"));
    result
}

/// Linux: the package manager, asking for the password through the desktop's own prompt.
fn install_deb(deb: &Path) -> Result<(), String> {
    run(Command::new("pkexec")
        .args(["apt-get", "install", "-y"])
        .arg(deb))
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    fn serve(body: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut buffer = [0u8; 1024];
                let _ = stream.read(&mut buffer);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        format!("http://{address}/file")
    }

    fn asset(url: String, body: &[u8]) -> Asset {
        Asset {
            platform: "macos".into(),
            name: "a.dmg".into(),
            url,
            sha256: Sha256::digest(body)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            size: body.len() as u64,
        }
    }

    #[test]
    fn a_file_matching_the_published_hash_and_size_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("a.dmg");
        let body = b"genuine release".to_vec();
        download(&asset(serve(body.clone()), &body), &target, false).unwrap();
        assert_eq!(fs::read(&target).unwrap(), body);
    }

    #[test]
    fn a_tampered_truncated_or_oversized_file_is_refused_and_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("a.dmg");
        let published = b"genuine release".to_vec();
        for served in [
            b"evil!! release".to_vec(),       // same size, other content
            b"genuine".to_vec(),              // truncated
            b"genuine release plus".to_vec(), // longer
        ] {
            let result = download(&asset(serve(served), &published), &target, false);
            assert!(matches!(result, Err(InstallError::Corrupt)), "{result:?}");
            assert!(!target.exists());
        }
    }

    #[test]
    fn plain_http_is_refused_by_the_real_installer() {
        let dir = tempfile::tempdir().unwrap();
        let body = b"x".to_vec();
        let result = SystemInstaller::new(dir.path().into())
            .install("1.0.0", &asset(serve(body.clone()), &body));
        assert!(
            matches!(result, Err(InstallError::Download(_))),
            "{result:?}"
        );
    }

    #[test]
    fn a_file_name_that_leaves_the_folder_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut bad = asset("https://example.test/x".into(), b"x");
        bad.name = "../../evil.exe".into();
        let result = SystemInstaller::new(dir.path().into()).install("1.0.0", &bad);
        assert!(matches!(result, Err(InstallError::Corrupt)));
    }

    #[test]
    fn swapping_the_executable_puts_the_new_file_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let (current, new) = (dir.path().join("app.exe"), dir.path().join("new.exe"));
        fs::write(&current, "old").unwrap();
        fs::write(&new, "new").unwrap();
        swap_file(&new, &current).unwrap();
        assert_eq!(fs::read_to_string(&current).unwrap(), "new");
        assert!(!current.with_extension("old").exists());
    }

    #[test]
    fn a_failed_swap_leaves_the_old_executable_working() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("app.exe");
        fs::write(&current, "old").unwrap();
        assert!(swap_file(&dir.path().join("missing.exe"), &current).is_err());
        assert_eq!(fs::read_to_string(&current).unwrap(), "old");
    }
}
