//! Checks finished downloads before anyone opens them. The local scanner does the real
//! work: Windows Defender or ClamAV, which look at the files here and send nothing.
//! VirusTotal is optional and only ever sees SHA-256 fingerprints of program files.

use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use sha2::{Digest, Sha256};
use t7_core::{safety, session::ScanVerdict};

use crate::fetch::agent;

pub struct ScanResult {
    pub verdict: ScanVerdict,
    pub message: String,
}

fn result(verdict: ScanVerdict, message: impl Into<String>) -> ScanResult {
    ScanResult { verdict, message: message.into() }
}

/// Runs a program with an argument list, never a command line built from text: file
/// names here are chosen by strangers.
fn run(program: &Path, args: &[&OsStr]) -> io::Result<i32> {
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(command.status()?.code().unwrap_or(-1))
}

pub fn local(path: &Path) -> ScanResult {
    // A relative path could start with "-" and be read as a flag.
    let Ok(path) = std::path::absolute(path) else {
        return result(ScanVerdict::Failed, "The scan failed: bad path.");
    };
    if cfg!(windows) {
        let defender = PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default())
            .join("Windows Defender")
            .join("MpCmdRun.exe");
        if !defender.is_file() {
            return result(ScanVerdict::Unavailable, "Windows Defender is not available on this PC.");
        }
        let args = ["-Scan".as_ref(), "-ScanType".as_ref(), "3".as_ref(), "-File".as_ref(), path.as_os_str()];
        match run(&defender, &args) {
            Ok(0) => result(ScanVerdict::Clean, "Windows Defender found nothing."),
            // Defender quarantines what it finds by itself.
            Ok(2) => result(ScanVerdict::Threat, "Windows Defender found a threat and quarantined it."),
            Ok(code) => result(ScanVerdict::Failed, format!("Windows Defender could not finish (code {code}).")),
            Err(e) => result(ScanVerdict::Failed, format!("The scan failed: {e}")),
        }
    } else {
        let args = ["-r".as_ref(), "--no-summary".as_ref(), "--infected".as_ref(), path.as_os_str()];
        match run(Path::new("clamscan"), &args) {
            Ok(0) => result(ScanVerdict::Clean, "ClamAV found nothing."),
            Ok(1) => result(ScanVerdict::Threat, "ClamAV found a threat. The file was left alone; delete it."),
            Ok(code) => result(ScanVerdict::Failed, format!("ClamAV could not finish (code {code}).")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                result(ScanVerdict::Unavailable, "Install ClamAV (clamscan) to scan downloads.")
            }
            Err(e) => result(ScanVerdict::Failed, format!("The scan failed: {e}")),
        }
    }
}

fn sha256(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Looks up the program files of a download by hash. Only hashes leave the machine, and
/// only for programs.
pub fn virus_total(key: &str, files: &[PathBuf]) -> ScanResult {
    // The free key allows four lookups a minute.
    let programs: Vec<&PathBuf> =
        files.iter().filter(|f| safety::is_program(&f.to_string_lossy())).take(4).collect();
    if programs.is_empty() {
        return result(ScanVerdict::Clean, "No programs to look up.");
    }
    let agent = agent(true);
    let mut flagged = Vec::new();
    for file in programs {
        let hash = match sha256(file) {
            Ok(hash) => hash,
            Err(e) => return result(ScanVerdict::Failed, format!("Could not read a program file: {e}")),
        };
        let url = format!("https://www.virustotal.com/api/v3/files/{hash}");
        let mut response = match agent.get(&url).header("x-apikey", key).call() {
            Ok(r) => r,
            Err(ureq::Error::StatusCode(404)) => continue, // never seen before
            Err(ureq::Error::StatusCode(code)) => {
                return result(ScanVerdict::Failed, format!("VirusTotal answered {code}."));
            }
            // The error text is not shown: it could repeat request details, key included.
            Err(_) => return result(ScanVerdict::Failed, "VirusTotal could not be reached."),
        };
        let malicious = response
            .body_mut()
            .read_to_string()
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|j| j.pointer("/data/attributes/last_analysis_stats/malicious")?.as_u64());
        match malicious {
            Some(0) => {}
            Some(n) => {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                flagged.push(format!("{name} ({n} engines)"));
            }
            None => return result(ScanVerdict::Failed, "VirusTotal sent a reply that makes no sense."),
        }
    }
    if flagged.is_empty() {
        result(ScanVerdict::Clean, "VirusTotal knows no problem with its programs.")
    } else {
        result(ScanVerdict::Threat, format!("VirusTotal flags {}.", flagged.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes() {
        let file = std::env::temp_dir().join(format!("t7-hash-{}", std::process::id()));
        std::fs::write(&file, b"abc").unwrap();
        assert_eq!(sha256(&file).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        std::fs::remove_file(file).unwrap();
    }
}
